//! `kn-spike-j`: the spike's processes and tools.
//!
//! ```text
//! kn-spike-j setup    [--partitions 16] [--vacuum queue|default] [--dup-window-s 120] [--reset]
//! kn-spike-j writer   --rate 1000 --duration 60 [--concurrency 32] [--tenants 8] [--update-pct 25]
//!                     [--rollback-pct 5] [--notify in-tx|after-commit|none] [--hot 300] [--log f]
//! kn-spike-j relay    [--tasks 4] [--batch 500] [--poll-ms 250] [--ack-log f] [--failpoint-after-ack p]
//! kn-spike-j verify   [--out f]
//! kn-spike-j monitor  --out f [--interval-ms 250]
//! kn-spike-j report   --writer-logs a,b --ack-logs x,y [--out f] [--label s]
//! kn-spike-j jobs-enqueue --count N [--tenants 8] [--fail-pct 0] [--max-attempts 5]
//! kn-spike-j jobs-run [--workers 4] [--lease-ms 2000] [--batch 20] [--until-empty]
//! kn-spike-j jobs-verify
//! ```
//!
//! Environment: `KN_DATABASE_URL` (app role), `KN_NATS_URL`.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::Write as _;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use async_nats::jetstream::{self, consumer::pull::OrderedConfig, consumer::DeliverPolicy};
use futures::StreamExt as _;
use kn_db::queue::{self, VacuumTuning};
use kn_db::{Db, Record, TenantId, Value, begin_platform, begin_tenant, insert, update_increment};
use kn_outbox::envelope::{ChangeType, OUTBOX_SEQ_HEADER, TENANT_ID_HEADER};
use kn_outbox::jobs::{Backoff, Jobs, Outcome, Worker, WorkerConfig};
use kn_outbox::outbox::{NotifyMode, Outbox, RecordChange};
use kn_outbox::relay::{Relay, RelayConfig, now_us};
use kn_outbox::{Error, Result, schema, streams};
use serde_json::{Map, Value as Json};
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;

struct Args {
    cmd: String,
    kv: HashMap<String, String>,
}

impl Args {
    fn parse() -> Self {
        let mut it = std::env::args().skip(1);
        let cmd = it.next().unwrap_or_default();
        let mut kv = HashMap::new();
        let rest: Vec<String> = it.collect();
        let mut i = 0;
        while i < rest.len() {
            let k = rest[i].trim_start_matches("--").to_owned();
            if i + 1 < rest.len() && !rest[i + 1].starts_with("--") {
                kv.insert(k, rest[i + 1].clone());
                i += 2;
            } else {
                kv.insert(k, "true".into());
                i += 1;
            }
        }
        Self { cmd, kv }
    }
    fn get<T: std::str::FromStr>(&self, k: &str, default: T) -> T {
        self.kv.get(k).and_then(|v| v.parse().ok()).unwrap_or(default)
    }
    fn str(&self, k: &str) -> Option<&str> {
        self.kv.get(k).map(String::as_str)
    }
    fn flag(&self, k: &str) -> bool {
        self.kv.get(k).is_some_and(|v| v == "true")
    }
}

fn env(name: &str) -> Result<String> {
    std::env::var(name).map_err(|_| Error::Config(format!("{name} is required")))
}

async fn nats() -> Result<jetstream::Context> {
    let url = env("KN_NATS_URL")?;
    let client = async_nats::ConnectOptions::new()
        .retry_on_initial_connect()
        .max_reconnects(None)
        .connection_timeout(Duration::from_secs(2))
        .request_timeout(Some(Duration::from_secs(5)))
        .connect(url)
        .await
        .map_err(Error::nats)?;
    Ok(jetstream::context::ContextBuilder::new()
        .timeout(Duration::from_secs(5))
        .max_ack_inflight(20_000)
        .build(client))
}

/// Fixed spike tenants (no real tenant data): `00000000-0000-4000-8000-<n>`.
fn tenant(n: usize) -> TenantId {
    TenantId::parse(&format!("00000000-0000-4000-8000-{:012x}", n + 1)).expect("static tenant id")
}

fn ctrl_c(cancel: CancellationToken) {
    tokio::spawn(async move {
        let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).ok();
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = async { if let Some(t) = term.as_mut() { t.recv().await; } else { std::future::pending::<()>().await } } => {}
        }
        cancel.cancel();
    });
}

#[tokio::main]
async fn main() {
    let args = Args::parse();
    let res = match args.cmd.as_str() {
        "setup" => cmd_setup(&args).await,
        "writer" => cmd_writer(&args).await,
        "relay" => cmd_relay(&args).await,
        "verify" => cmd_verify(&args).await,
        "monitor" => cmd_monitor(&args).await,
        "report" => cmd_report(&args),
        "jobs-enqueue" => cmd_jobs_enqueue(&args).await,
        "jobs-run" => cmd_jobs_run(&args).await,
        "jobs-verify" => cmd_jobs_verify(&args).await,
        other => Err(Error::Config(format!("unknown command {other:?}"))),
    };
    if let Err(e) = res {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}

// ------------------------------------------------------------------------------------- setup

async fn cmd_setup(a: &Args) -> Result<()> {
    let db = schema::connect(&env("KN_DATABASE_URL")?, 2, "kn-setup").await?;
    let vacuum = match a.str("vacuum").unwrap_or("queue") {
        "default" => VacuumTuning::Default,
        _ => VacuumTuning::Queue { dead_rows: a.get("vacuum-dead-rows", 5000) },
    };
    let partitions: i16 = a.get("partitions", schema::DEFAULT_PARTITIONS);
    schema::setup(&db, partitions, vacuum, a.flag("reset")).await?;
    let js = nats().await?;
    let window = Duration::from_secs(a.get("dup-window-s", 120));
    streams::ensure_streams(&js, streams::reference_streams(window), a.flag("reset")).await?;
    println!("setup ok: partitions={partitions} vacuum={vacuum:?} dup_window={window:?}");
    Ok(())
}

// ------------------------------------------------------------------------------------ writer

struct WriterShared {
    db: Db,
    outbox: Outbox,
    orders: kn_db::CollectionDef,
    hot: Mutex<Vec<(TenantId, String)>>,
    hot_cap: usize,
    tenants: usize,
    update_pct: u32,
    rollback_pct: u32,
    ticket: AtomicU64,
    committed: AtomicU64,
    rolled_back: AtomicU64,
    errors: AtomicU64,
    slim: AtomicU64,
    /// Baseline for the WAL comparison: business write only, no outbox row.
    no_outbox: bool,
}

fn record_json(r: &Record) -> Map<String, Json> {
    let mut m = Map::new();
    m.insert("id".into(), Json::String(r.id.clone()));
    for (k, v) in &r.values {
        let j = match v {
            Value::Null => Json::Null,
            Value::Bool(b) => Json::Bool(*b),
            Value::Int(i) => Json::from(*i),
            Value::Float(f) => serde_json::Number::from_f64(*f).map_or(Json::Null, Json::Number),
            Value::Text(s) => Json::String(s.clone()),
        };
        m.insert(k.clone(), j);
    }
    m
}

enum Op {
    Create,
    Update(TenantId, String),
}

impl WriterShared {
    /// One business write + its event in one tenant transaction. `Ok(Some((seq, commit_us,
    /// kind)))` when committed, `Ok(None)` when deliberately rolled back.
    async fn write(&self, k: u64) -> Result<Option<(i64, i64, char)>> {
        let rollback = !self.no_outbox && fastrand::u32(0..100) < self.rollback_pct;
        let note = if rollback { format!("rb-{k}") } else { format!("ok-{k}") };
        let op = if !self.no_outbox && fastrand::u32(0..100) < self.update_pct {
            let hot = self.hot.lock().await;
            if hot.is_empty() {
                Op::Create
            } else {
                let (t, id) = hot[fastrand::usize(0..hot.len())].clone();
                Op::Update(t, id)
            }
        } else {
            Op::Create
        };
        let (tenant, emitted, kind, rec_id) = match op {
            Op::Create => {
                let tenant = tenant(fastrand::usize(0..self.tenants));
                let mut tx = begin_tenant(&self.db, tenant).await?;
                let rec = insert(
                    &mut tx,
                    &self.orders,
                    &[
                        ("amount", Value::Int(i64::from(fastrand::u32(1..100_000)))),
                        ("note", Value::Text(note)),
                        ("version", Value::Int(1)),
                    ],
                )
                .await?;
                if self.no_outbox {
                    tx.commit().await?;
                    self.committed.fetch_add(1, Ordering::Relaxed);
                    return Ok(None);
                }
                let em = self
                    .outbox
                    .emit_record_changed(
                        &mut tx,
                        RecordChange {
                            collection: self.orders.name(),
                            record_id: &rec.id,
                            change: ChangeType::Created,
                            data: Some(record_json(&rec)),
                            previous: None,
                            changed_fields: vec![],
                            user_id: Some("loadgen"),
                            contains_masked_fields: false,
                            owner_scoped: false,
                        },
                    )
                    .await?;
                if rollback {
                    tx.rollback().await?;
                    self.rolled_back.fetch_add(1, Ordering::Relaxed);
                    return Ok(None);
                }
                tx.commit().await?;
                (tenant, em, 'c', Some(rec.id))
            }
            Op::Update(tenant, id) => {
                let mut tx = begin_tenant(&self.db, tenant).await?;
                let Some(rec) =
                    update_increment(&mut tx, &self.orders, &id, "version", &[("note", Value::Text(note))]).await?
                else {
                    tx.rollback().await?;
                    return Err(Error::Config(format!("hot record {id} vanished")));
                };
                let version = match rec.values.get("version") {
                    Some(Value::Int(v)) => *v,
                    _ => 0,
                };
                let mut prev = Map::new();
                prev.insert("version".into(), Json::from(version - 1));
                let em = self
                    .outbox
                    .emit_record_changed(
                        &mut tx,
                        RecordChange {
                            collection: self.orders.name(),
                            record_id: &rec.id,
                            change: ChangeType::Updated,
                            data: Some(record_json(&rec)),
                            previous: Some(prev),
                            changed_fields: vec!["version".into(), "note".into()],
                            user_id: Some("loadgen"),
                            contains_masked_fields: false,
                            owner_scoped: false,
                        },
                    )
                    .await?;
                if rollback {
                    tx.rollback().await?;
                    self.rolled_back.fetch_add(1, Ordering::Relaxed);
                    return Ok(None);
                }
                tx.commit().await?;
                (tenant, em, 'u', None)
            }
        };
        let commit_us = now_us();
        self.outbox.after_commit(&self.db).await?;
        if emitted.slim {
            self.slim.fetch_add(1, Ordering::Relaxed);
        }
        if let Some(id) = rec_id {
            let mut hot = self.hot.lock().await;
            if hot.len() < self.hot_cap {
                hot.push((tenant, id));
            } else {
                let i = fastrand::usize(0..hot.len());
                hot[i] = (tenant, id);
            }
        }
        self.committed.fetch_add(1, Ordering::Relaxed);
        Ok(Some((emitted.seq, commit_us, kind)))
    }
}

async fn cmd_writer(a: &Args) -> Result<()> {
    let rate: f64 = a.get("rate", 1000.0);
    let duration = Duration::from_secs_f64(a.get("duration", 60.0));
    let concurrency: usize = a.get("concurrency", 32);
    let notify: NotifyMode = a.str("notify").unwrap_or("in-tx").parse()?;
    let partitions: i16 = a.get("partitions", schema::DEFAULT_PARTITIONS);
    let db = Db::connect(
        &env("KN_DATABASE_URL")?,
        kn_db::DbOptions {
            max_connections: u32::try_from(concurrency + 2).unwrap_or(64),
            statement_timeout: Some(Duration::from_secs(10)),
            application_name: Some("kn-writer".into()),
            ..kn_db::DbOptions::default()
        },
    )
    .await?;
    let shared = Arc::new(WriterShared {
        db,
        outbox: Outbox::new(schema::outbox_table(partitions)?, notify)?,
        orders: schema::orders(),
        hot: Mutex::new(Vec::new()),
        hot_cap: a.get("hot", 300),
        tenants: a.get("tenants", 8),
        update_pct: a.get("update-pct", 25),
        rollback_pct: a.get("rollback-pct", 5),
        ticket: AtomicU64::new(0),
        committed: AtomicU64::new(0),
        rolled_back: AtomicU64::new(0),
        errors: AtomicU64::new(0),
        slim: AtomicU64::new(0),
        no_outbox: a.flag("no-outbox"),
    });
    let log_path = a.str("log").map(str::to_owned);
    let (log_tx, mut log_rx) = tokio::sync::mpsc::unbounded_channel::<(i64, i64, char)>();
    let logger = tokio::spawn(async move {
        let Some(path) = log_path else {
            while log_rx.recv().await.is_some() {}
            return;
        };
        let file = std::fs::OpenOptions::new().create(true).append(true).open(&path).expect("writer log");
        let mut out = std::io::BufWriter::with_capacity(1 << 20, file);
        let mut tick = tokio::time::interval(Duration::from_millis(250));
        loop {
            tokio::select! {
                m = log_rx.recv() => match m {
                    Some((seq, us, k)) => { let _ = writeln!(out, "{seq} {us} {k}"); }
                    None => break,
                },
                _ = tick.tick() => { let _ = out.flush(); }
            }
        }
        let _ = out.flush();
    });

    let start = tokio::time::Instant::now();
    let interval = Duration::from_secs_f64(1.0 / rate);
    let total = (duration.as_secs_f64() * rate) as u64;
    let mut tasks = tokio::task::JoinSet::new();
    for _ in 0..concurrency {
        let s = shared.clone();
        let log_tx = log_tx.clone();
        tasks.spawn(async move {
            loop {
                let k = s.ticket.fetch_add(1, Ordering::Relaxed);
                if k >= total {
                    break;
                }
                let due = start + interval.mul_f64(k as f64);
                tokio::time::sleep_until(due).await;
                match s.write(k).await {
                    Ok(Some(entry)) => {
                        let _ = log_tx.send(entry);
                    }
                    Ok(None) => {}
                    Err(e) => {
                        if s.errors.fetch_add(1, Ordering::Relaxed) < 5 {
                            eprintln!("writer: {e}");
                        }
                    }
                }
            }
        });
    }
    drop(log_tx);
    let progress = {
        let s = shared.clone();
        tokio::spawn(async move {
            let mut last = 0;
            let mut tick = tokio::time::interval(Duration::from_secs(5));
            tick.tick().await;
            loop {
                tick.tick().await;
                let c = s.committed.load(Ordering::Relaxed);
                eprintln!(
                    "writer: {:.0}/s committed (total {c}, rolled back {}, errors {})",
                    (c - last) as f64 / 5.0,
                    s.rolled_back.load(Ordering::Relaxed),
                    s.errors.load(Ordering::Relaxed)
                );
                last = c;
            }
        })
    };
    while tasks.join_next().await.is_some() {}
    progress.abort();
    let elapsed = start.elapsed().as_secs_f64();
    let _ = logger.await;
    let c = shared.committed.load(Ordering::Relaxed);
    println!(
        "writer done: committed={c} rolled_back={} errors={} slim={} elapsed={elapsed:.1}s committed_rate={:.0}/s",
        shared.rolled_back.load(Ordering::Relaxed),
        shared.errors.load(Ordering::Relaxed),
        shared.slim.load(Ordering::Relaxed),
        c as f64 / elapsed
    );
    Ok(())
}

// ------------------------------------------------------------------------------------- relay

async fn cmd_relay(a: &Args) -> Result<()> {
    let url = env("KN_DATABASE_URL")?;
    let cfg = RelayConfig {
        tasks: a.get("tasks", 4),
        batch: a.get("batch", 500),
        poll: Duration::from_millis(a.get("poll-ms", 250)),
        ack_timeout: Duration::from_millis(a.get("ack-timeout-ms", 5000)),
        failpoint_after_ack: a.get("failpoint-after-ack", 0.0),
        ack_log: a.str("ack-log").map(Into::into),
    };
    let partitions: i16 = a.get("partitions", schema::DEFAULT_PARTITIONS);
    let db = schema::connect(&url, u32::try_from(cfg.tasks + 1).unwrap_or(8), "kn-relay").await?;
    let js = nats().await?;
    let relay = Relay::new(db, js, schema::outbox_table(partitions)?, cfg);
    let stats = relay.stats();
    let cancel = CancellationToken::new();
    ctrl_c(cancel.clone());
    let every: u64 = a.get("stats-every", 5);
    let printer = tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_secs(every));
        tick.tick().await;
        let mut last = 0;
        loop {
            tick.tick().await;
            let p = stats.published.load(Ordering::Relaxed);
            eprintln!(
                "relay {}: {:.0}/s published (total {p}, duplicates {}, batches {}, transient errors {}, dead {})",
                std::process::id(),
                (p - last) as f64 / every as f64,
                stats.duplicates.load(Ordering::Relaxed),
                stats.batches.load(Ordering::Relaxed),
                stats.transient_errors.load(Ordering::Relaxed),
                stats.dead_lettered.load(Ordering::Relaxed),
            );
            last = p;
        }
    });
    relay.run(url, cancel).await?;
    printer.abort();
    Ok(())
}

// ------------------------------------------------------------------------------------ verify

#[derive(Default)]
struct MsgFacts {
    count: u64,
    /// record id -> [(stream seq, version, outbox seq)]
    by_record: HashMap<String, Vec<(u64, i64, i64)>>,
    msg_ids: HashMap<String, u32>,
    rolled_back_leaks: u64,
    header_mismatches: u64,
    slim: u64,
}

async fn read_stream(js: &jetstream::Context) -> Result<MsgFacts> {
    let mut stream = js.get_stream(streams::RECORDS_STREAM).await.map_err(Error::nats)?;
    let info = stream.info().await.map_err(Error::nats)?.clone();
    let total = info.state.messages;
    let mut facts = MsgFacts::default();
    if total == 0 {
        return Ok(facts);
    }
    let consumer = stream
        .create_consumer(OrderedConfig {
            deliver_policy: DeliverPolicy::All,
            ..Default::default()
        })
        .await
        .map_err(Error::nats)?;
    let mut msgs = consumer.messages().await.map_err(Error::nats)?;
    while facts.count < total {
        let m = tokio::time::timeout(Duration::from_secs(10), msgs.next())
            .await
            .map_err(|_| Error::Nats(format!("stream read stalled at {} of {total}", facts.count)))?
            .ok_or_else(|| Error::Nats("stream ended early".into()))?
            .map_err(Error::nats)?;
        let stream_seq = m.info().map_err(Error::nats)?.stream_sequence;
        facts.count += 1;
        let headers = m.headers.clone().unwrap_or_default();
        let msg_id = headers.get("Nats-Msg-Id").map(|v| v.as_str().to_owned()).unwrap_or_default();
        *facts.msg_ids.entry(msg_id.clone()).or_default() += 1;
        let outbox_seq: i64 = headers.get(OUTBOX_SEQ_HEADER).and_then(|v| v.as_str().parse().ok()).unwrap_or(-1);
        let tenant_hdr = headers.get(TENANT_ID_HEADER).map(|v| v.as_str().to_owned()).unwrap_or_default();
        let body: Json = serde_json::from_slice(&m.payload).unwrap_or(Json::Null);
        let p = &body["payload"];
        let record = p["recordId"].as_str().unwrap_or_default().to_owned();
        let tenant_body = body["tenantId"].as_str().unwrap_or_default();
        let expected_subject = format!("kelta.record.changed.{tenant_body}.orders");
        if body["eventId"].as_str() != Some(msg_id.as_str())
            || tenant_hdr != tenant_body
            || m.subject.as_str() != expected_subject
        {
            facts.header_mismatches += 1;
        }
        if p["payloadOmitted"].as_bool() == Some(true) {
            facts.slim += 1;
        }
        if p["data"]["note"].as_str().is_some_and(|n| n.starts_with("rb-")) {
            facts.rolled_back_leaks += 1;
        }
        let version = p["data"]["version"].as_i64().unwrap_or(-1);
        facts.by_record.entry(record).or_default().push((stream_seq, version, outbox_seq));
    }
    Ok(facts)
}

async fn cmd_verify(a: &Args) -> Result<()> {
    let db = schema::connect(&env("KN_DATABASE_URL")?, 2, "kn-verify").await?;
    let mut tx = begin_platform(&db).await?;
    let records = kn_db::platform_scan(&mut tx, &schema::orders()).await?;
    let (outbox_live, outbox_dead) = queue::depth(&mut tx, &schema::outbox_table(a.get("partitions", schema::DEFAULT_PARTITIONS))?).await?;
    tx.rollback().await?;
    let js = nats().await?;
    let facts = read_stream(&js).await?;

    let mut lost = 0u64; // committed (record, version) with no message
    let mut duplicated = 0u64; // committed (record, version) with more than one message
    let mut phantom = 0u64; // message for a version that was never committed
    let mut reordered = 0u64; // records whose versions are not increasing in stream order
    let mut expected = 0u64;
    let db_ids: HashSet<&str> = records.iter().map(|r| r.id.as_str()).collect();
    for r in &records {
        let v = match r.values.get("version") {
            Some(Value::Int(v)) => *v,
            _ => 0,
        };
        expected += u64::try_from(v).unwrap_or(0);
        let msgs = facts.by_record.get(&r.id).map(Vec::as_slice).unwrap_or(&[]);
        let mut per_version: BTreeMap<i64, u32> = BTreeMap::new();
        for (_, ver, _) in msgs {
            *per_version.entry(*ver).or_default() += 1;
        }
        for ver in 1..=v {
            match per_version.get(&ver).copied().unwrap_or(0) {
                0 => lost += 1,
                1 => {}
                _ => duplicated += 1,
            }
        }
        phantom += per_version.keys().filter(|ver| **ver < 1 || **ver > v).count() as u64;
        let mut by_stream = msgs.to_vec();
        by_stream.sort_by_key(|m| m.0);
        if by_stream.windows(2).any(|w| w[1].1 <= w[0].1) {
            reordered += 1;
        }
    }
    let orphan_records = facts.by_record.keys().filter(|id| !db_ids.contains(id.as_str())).count() as u64;
    let dup_msg_ids = facts.msg_ids.values().filter(|c| **c > 1).count() as u64;
    let pass = lost == 0
        && duplicated == 0
        && phantom == 0
        && orphan_records == 0
        && dup_msg_ids == 0
        && facts.rolled_back_leaks == 0
        && facts.header_mismatches == 0
        && outbox_live == 0
        && outbox_dead == 0
        && facts.count == expected;
    let line = format!(
        "verify {}: records={} committed_events={expected} stream_messages={} lost={lost} duplicated={duplicated} \
         dup_msg_ids={dup_msg_ids} phantom_versions={phantom} messages_for_unknown_records={orphan_records} \
         rolled_back_leaks={} header_mismatches={} reordered_records={reordered} slim={} outbox_live={outbox_live} outbox_dead={outbox_dead}",
        if pass { "PASS" } else { "FAIL" },
        records.len(),
        facts.count,
        facts.rolled_back_leaks,
        facts.header_mismatches,
        facts.slim,
    );
    println!("{line}");
    if let Some(out) = a.str("out") {
        let mut f = std::fs::OpenOptions::new().create(true).append(true).open(out)?;
        writeln!(f, "{line}")?;
    }
    if pass { Ok(()) } else { Err(Error::Config("verification failed".into())) }
}

// ----------------------------------------------------------------------------------- monitor

async fn cmd_monitor(a: &Args) -> Result<()> {
    let db = schema::connect(&env("KN_DATABASE_URL")?, 1, "kn-monitor").await?;
    let q = schema::outbox_table(a.get("partitions", schema::DEFAULT_PARTITIONS))?;
    let interval = Duration::from_millis(a.get("interval-ms", 250));
    let out = a.str("out").ok_or_else(|| Error::Config("--out".into()))?;
    let mut f = std::io::BufWriter::new(std::fs::OpenOptions::new().create(true).append(true).open(out)?);
    let cancel = CancellationToken::new();
    ctrl_c(cancel.clone());
    let mut tick = tokio::time::interval(interval);
    while !cancel.is_cancelled() {
        tokio::select! { _ = tick.tick() => {}, () = cancel.cancelled() => break }
        let sample = async {
            let mut tx = begin_platform(&db).await?;
            let d = queue::depth(&mut tx, &q).await?;
            tx.rollback().await?;
            Ok::<_, Error>(d)
        };
        match tokio::time::timeout(Duration::from_secs(2), sample).await {
            Ok(Ok((live, dead))) => writeln!(f, "{} {live} {dead}", now_us() / 1000)?,
            Ok(Err(_)) | Err(_) => writeln!(f, "{} -1 -1", now_us() / 1000)?,
        }
        f.flush()?;
    }
    Ok(())
}

// ------------------------------------------------------------------------------------ report

fn read_pairs(paths: &str, cols: usize) -> Result<Vec<Vec<i64>>> {
    let mut out = Vec::new();
    for p in paths.split(',').filter(|p| !p.is_empty()) {
        let text = std::fs::read_to_string(p)?;
        for line in text.lines() {
            let v: Vec<i64> = line
                .split_whitespace()
                .take(cols)
                .map(|x| x.parse().unwrap_or(i64::MIN))
                .collect();
            if v.len() == cols && v.iter().all(|x| *x != i64::MIN) {
                out.push(v);
            }
        }
    }
    Ok(out)
}

fn pct(sorted: &[i64], p: f64) -> i64 {
    if sorted.is_empty() {
        return 0;
    }
    let idx = ((sorted.len() as f64 - 1.0) * p).round() as usize;
    sorted[idx.min(sorted.len() - 1)]
}

fn cmd_report(a: &Args) -> Result<()> {
    // writer: seq commit_us kind (kind parsed as non-number -> keep first 2 cols)
    let writer = read_pairs(a.str("writer-logs").unwrap_or(""), 2)?;
    // relay: seq ack_us created_us dup partition
    let acks = read_pairs(a.str("ack-logs").unwrap_or(""), 4)?;
    let mut first_ack: HashMap<i64, (i64, i64)> = HashMap::new(); // seq -> (ack_us of the stored copy, created_us)
    for v in &acks {
        let (seq, ack, created, dup) = (v[0], v[1], v[2], v[3]);
        let e = first_ack.entry(seq).or_insert((i64::MAX, created));
        // Prefer the non-duplicate ack (the copy that was stored); else the earliest.
        if dup == 0 || e.0 == i64::MAX {
            e.0 = e.0.min(ack);
        }
    }
    let mut lag: Vec<i64> = Vec::new();
    let mut commits: Vec<i64> = Vec::new();
    let from_us: i64 = a.get("from-us", i64::MIN);
    let to_us: i64 = a.get("to-us", i64::MAX);
    for v in writer.iter().filter(|v| v[1] >= from_us && v[1] < to_us) {
        commits.push(v[1]);
        if let Some((ack, _)) = first_ack.get(&v[0]) {
            lag.push(ack - v[1]);
        }
    }
    let mut insert_lag: Vec<i64> = first_ack.values().map(|(a, c)| a - c).collect();
    lag.sort_unstable();
    insert_lag.sort_unstable();
    commits.sort_unstable();
    let span_s = if commits.len() > 1 {
        (commits[commits.len() - 1] - commits[0]) as f64 / 1e6
    } else {
        0.0
    };
    // Per-second commit buckets (steady state: drop first and last second).
    let mut buckets: BTreeMap<i64, u64> = BTreeMap::new();
    for c in &commits {
        *buckets.entry(c / 1_000_000).or_default() += 1;
    }
    let inner: Vec<u64> = buckets.values().copied().skip(1).collect::<Vec<_>>();
    let inner = &inner[..inner.len().saturating_sub(1)];
    let (min_s, max_s) = (inner.iter().min().copied().unwrap_or(0), inner.iter().max().copied().unwrap_or(0));
    let ms = |us: i64| us as f64 / 1000.0;
    let line = format!(
        "| {} | {} | {:.0} | {min_s} / {max_s} | {} | {:.1} | {:.1} | {:.1} | {:.1} | {:.1} | {:.1} |",
        a.str("label").unwrap_or("-"),
        commits.len(),
        commits.len() as f64 / span_s.max(1e-9),
        lag.len(),
        ms(pct(&lag, 0.5)),
        ms(pct(&lag, 0.9)),
        ms(pct(&lag, 0.99)),
        ms(pct(&lag, 0.999)),
        ms(lag.last().copied().unwrap_or(0)),
        ms(pct(&insert_lag, 0.99)),
    );
    println!("| run | commits | commits/s | min/max per s | lag samples | p50 ms | p90 ms | p99 ms | p99.9 ms | max ms | insert→ack p99 ms |");
    println!("|---|---|---|---|---|---|---|---|---|---|---|");
    println!("{line}");
    if let Some(out) = a.str("out") {
        let mut f = std::fs::OpenOptions::new().create(true).append(true).open(out)?;
        writeln!(f, "{line}")?;
    }
    Ok(())
}

// -------------------------------------------------------------------------------------- jobs

async fn cmd_jobs_enqueue(a: &Args) -> Result<()> {
    let db = schema::connect(&env("KN_DATABASE_URL")?, 18, "kn-jobs-enqueue").await?;
    let jobs = Jobs::new(schema::jobs_table()?)?;
    let count: usize = a.get("count", 1000);
    let tenants: usize = a.get("tenants", 8);
    let fail_pct: u32 = a.get("fail-pct", 0);
    let max_attempts: i32 = a.get("max-attempts", 5);
    let started = Instant::now();
    let next = Arc::new(AtomicU64::new(0));
    let mut set = tokio::task::JoinSet::new();
    for _ in 0..16 {
        let (db, jobs, next) = (db.clone(), jobs.clone(), next.clone());
        set.spawn(async move {
            loop {
                let i = usize::try_from(next.fetch_add(1, Ordering::Relaxed)).unwrap_or(usize::MAX);
                if i >= count {
                    return Ok::<_, Error>(());
                }
                let t = tenant(i % tenants);
                let mut tx = begin_tenant(&db, t).await?;
                // payload: "<n>": a job that fails its first n attempts.
                let fail_first =
                    if fastrand::u32(0..100) < fail_pct { fastrand::i32(1..=max_attempts + 1) } else { 0 };
                jobs.enqueue(&mut tx, "spike.create-order", fail_first.to_string().as_bytes(), max_attempts, None)
                    .await?;
                tx.commit().await?;
            }
        });
    }
    while let Some(r) = set.join_next().await {
        r.map_err(|e| Error::Config(e.to_string()))??;
    }
    println!("enqueued {count} jobs in {:.1}s", started.elapsed().as_secs_f64());
    Ok(())
}

/// The spike's job: create an order + its outbox event + complete the job, in one TenantTx.
async fn create_order_job(db: Db, jobs: Jobs, job: kn_db::queue::Claimed, work: Duration) -> Result<()> {
    if !work.is_zero() {
        tokio::time::sleep(work).await;
    }
    let fail_first: i32 = std::str::from_utf8(&job.payload).ok().and_then(|s| s.parse().ok()).unwrap_or(0);
    if job.attempts <= fail_first {
        return Err(Error::Config(format!("injected failure on attempt {}", job.attempts)));
    }
    let orders = schema::orders();
    let outbox = Outbox::new(schema::outbox_table(schema::DEFAULT_PARTITIONS)?, NotifyMode::InTx)?;
    let mut tx = begin_tenant(&db, job.tenant).await?;
    let rec = insert(
        &mut tx,
        &orders,
        &[
            ("amount", Value::Int(1)),
            ("note", Value::Text(format!("job-{}", job.id))),
            ("version", Value::Int(1)),
        ],
    )
    .await?;
    outbox
        .emit_record_changed(
            &mut tx,
            RecordChange {
                collection: orders.name(),
                record_id: &rec.id,
                change: ChangeType::Created,
                data: Some(record_json(&rec)),
                previous: None,
                changed_fields: vec![],
                user_id: None,
                contains_masked_fields: false,
                owner_scoped: false,
            },
        )
        .await?;
    jobs.complete_in(&mut tx, &job).await?;
    tx.commit().await?;
    Ok(())
}

async fn cmd_jobs_run(a: &Args) -> Result<()> {
    let workers: usize = a.get("workers", 4);
    let db = schema::connect(&env("KN_DATABASE_URL")?, u32::try_from(workers * 2 + 1).unwrap_or(16), "kn-jobs").await?;
    let jobs = Jobs::new(schema::jobs_table()?)?;
    let cfg = WorkerConfig {
        lease: Duration::from_millis(a.get("lease-ms", 2000)),
        batch: a.get("batch", 20),
        backoff: Backoff {
            base: Duration::from_millis(a.get("backoff-ms", 50)),
            cap: Duration::from_secs(2),
            jitter: 0.2,
        },
    };
    let until_empty = a.flag("until-empty");
    let work = Duration::from_millis(a.get("work-ms", 0));
    let cancel = CancellationToken::new();
    ctrl_c(cancel.clone());
    let done = Arc::new(AtomicU64::new(0));
    let retried = Arc::new(AtomicU64::new(0));
    let dead = Arc::new(AtomicU64::new(0));
    let lost = Arc::new(AtomicU64::new(0));
    let started = Instant::now();
    let mut set = tokio::task::JoinSet::new();
    for _ in 0..workers {
        let w = Worker::new(db.clone(), jobs.clone(), cfg.clone());
        let (cancel, done, retried, dead, lost, db) =
            (cancel.clone(), done.clone(), retried.clone(), dead.clone(), lost.clone(), db.clone());
        let jobs = jobs.clone();
        set.spawn(async move {
            let mut idle_rounds = 0;
            while !cancel.is_cancelled() {
                let out = match w.run_once(|db, jobs, job| create_order_job(db, jobs, job, work)).await {
                    Ok(o) => o,
                    Err(e) => {
                        eprintln!("jobs: {e}");
                        tokio::time::sleep(Duration::from_millis(200)).await;
                        continue;
                    }
                };
                if out.is_empty() {
                    if until_empty {
                        let mut tx = begin_platform(&db).await.ok();
                        let depth = match tx.as_mut() {
                            Some(tx) => queue::depth(tx, jobs.table()).await.ok(),
                            None => None,
                        };
                        if depth.is_some_and(|(live, _)| live == 0) {
                            idle_rounds += 1;
                            if idle_rounds > 2 {
                                break;
                            }
                        }
                    }
                    tokio::time::sleep(Duration::from_millis(50)).await;
                    continue;
                }
                idle_rounds = 0;
                for (_, o) in out {
                    match o {
                        Outcome::Completed => done.fetch_add(1, Ordering::Relaxed),
                        Outcome::Retried { .. } => retried.fetch_add(1, Ordering::Relaxed),
                        Outcome::DeadLettered { .. } => dead.fetch_add(1, Ordering::Relaxed),
                        Outcome::LeaseLost => lost.fetch_add(1, Ordering::Relaxed),
                    };
                }
            }
        });
    }
    while set.join_next().await.is_some() {}
    let s = started.elapsed().as_secs_f64();
    let d = done.load(Ordering::Relaxed);
    println!(
        "jobs-run: completed={d} retried={} dead={} lease_lost={} in {s:.1}s ({:.0} jobs/s)",
        retried.load(Ordering::Relaxed),
        dead.load(Ordering::Relaxed),
        lost.load(Ordering::Relaxed),
        d as f64 / s
    );
    Ok(())
}

async fn cmd_jobs_verify(a: &Args) -> Result<()> {
    let db = schema::connect(&env("KN_DATABASE_URL")?, 2, "kn-jobs-verify").await?;
    let jobs = schema::jobs_table()?;
    let mut tx = begin_platform(&db).await?;
    let records = kn_db::platform_scan(&mut tx, &schema::orders()).await?;
    let (live, dead) = queue::depth(&mut tx, &jobs).await?;
    let dead_items = queue::dead_items(&mut tx, &jobs).await?;
    tx.rollback().await?;
    let mut per_job: HashMap<String, u32> = HashMap::new();
    for r in &records {
        if let Some(Value::Text(n)) = r.values.get("note")
            && n.starts_with("job-")
        {
            *per_job.entry(n.clone()).or_default() += 1;
        }
    }
    let expected: u64 = a.get("expect-completed", 0);
    let effects = per_job.len() as u64;
    let doubled = per_job.values().filter(|c| **c > 1).count();
    let pass = doubled == 0 && live == 0 && (expected == 0 || effects + dead as u64 == expected);
    let line = format!(
        "jobs-verify {}: jobs_with_effect={effects} doubled_effects={doubled} live={live} dead={dead} expected_total={expected} dead_sample={:?}",
        if pass { "PASS" } else { "FAIL" },
        dead_items.iter().take(2).collect::<Vec<_>>()
    );
    println!("{line}");
    if let Some(out) = a.str("out") {
        let mut f = std::fs::OpenOptions::new().create(true).append(true).open(out)?;
        writeln!(f, "{line}")?;
    }
    if pass { Ok(()) } else { Err(Error::Config("jobs verification failed".into())) }
}
