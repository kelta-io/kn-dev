//! `kn-spike-h`: the spike's processes and reports.
//!
//! ```text
//! kn-spike-h ttl-probe        [--prefix p]
//! kn-spike-h sessions-bench   --n 2000 --concurrency 1 [--mode bucket|perkey] [--preload 10000] --label s --out f
//! kn-spike-h sessions-outage  --duration 40 --rate 100 --log f
//! kn-spike-h sessions-outage-report --log f --outages f --out f
//! kn-spike-h revoke-preload   --count 10000 [--bucket b]
//! kn-spike-h revoke-listen    --id L1 --duration 60 --log f [--bucket b]
//! kn-spike-h revoke-emit      --count 1000 --rate 50 --log f [--concurrency 1] [--tag t] [--retry]
//! kn-spike-h revoke-report    --emit f --listen a,b,c --label s --out f
//! kn-spike-h cache-writer     --file f --interval-ms 250 --duration 30 --log f
//! kn-spike-h cache-reader     --id r1 --file f --ttl-ms 2000 --duration 30 --log f [--no-invalidation]
//! kn-spike-h cache-report     --writer f --readers a,b --label s --ttl-ms 2000 --out f
//! kn-spike-h edge             --id r1 --cluster c --mode local|static|sync --plan p.json --start-ms T --log f
//! kn-spike-h rl-report        --plan p.json --logs a,b --label s --out f [--warmup 1]
//! ```
//!
//! Environment: `KN_NATS_URL`.

use std::collections::{BTreeMap, HashMap};
use std::io::{BufRead as _, BufReader, BufWriter, Write as _};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use futures::StreamExt as _;
use kn_edge_state::cache::{InvalidatingCache, publish_invalidation};
use kn_edge_state::conn::{Nats, connect};
use kn_edge_state::ratelimit::cluster::{Cluster, ClusterConfig, SplitMode};
use kn_edge_state::ratelimit::policy::{self, BurstPolicy, ExemptCidrs, IpPathBudgets, Limit};
use kn_edge_state::ratelimit::{EdgeLimiter, EdgePolicy};
use kn_edge_state::revocation::{Marker, RevocationConfig, RevocationStore, RevocationView};
use kn_edge_state::sessions::{SessionConfig, SessionStore, TtlMode};
use kn_edge_state::stats::summarize;
use kn_edge_state::{now_ms, now_us};
use serde::Deserialize;
use serde_json::Value as Json;

type Res<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

struct Args {
    cmd: String,
    kv: HashMap<String, String>,
}

impl Args {
    fn parse() -> Self {
        let mut it = std::env::args().skip(1);
        let cmd = it.next().unwrap_or_default();
        let rest: Vec<String> = it.collect();
        let mut kv = HashMap::new();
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
    fn s(&self, k: &str, d: &str) -> String {
        self.kv.get(k).cloned().unwrap_or_else(|| d.to_owned())
    }
    fn n<T: std::str::FromStr>(&self, k: &str, d: T) -> T {
        self.kv.get(k).and_then(|v| v.parse().ok()).unwrap_or(d)
    }
    fn flag(&self, k: &str) -> bool {
        self.kv.contains_key(k)
    }
    fn req(&self, k: &str) -> Res<String> {
        self.kv
            .get(k)
            .cloned()
            .ok_or_else(|| format!("--{k} is required").into())
    }
}

fn nats_url() -> String {
    std::env::var("KN_NATS_URL").unwrap_or_else(|_| "nats://127.0.0.1:4222".into())
}

async fn nats(name: &str) -> Res<Nats> {
    Ok(connect(&nats_url(), name, Duration::from_secs(1)).await?)
}

fn writer(path: &str) -> Res<Arc<Mutex<BufWriter<std::fs::File>>>> {
    Ok(Arc::new(Mutex::new(BufWriter::new(std::fs::File::create(
        path,
    )?))))
}

fn append(path: &str, text: &str) -> Res<()> {
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?;
    f.write_all(text.as_bytes())?;
    Ok(())
}

fn lines(path: &str) -> Res<Vec<Vec<String>>> {
    let f = std::fs::File::open(path)?;
    Ok(BufReader::new(f)
        .lines()
        .map_while(Result::ok)
        .filter(|l| !l.starts_with('#') && !l.trim().is_empty())
        .map(|l| l.split_whitespace().map(str::to_owned).collect())
        .collect())
}

fn main() -> Res<()> {
    let args = Args::parse();
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()?;
    rt.block_on(async move {
        match args.cmd.as_str() {
            "ttl-probe" => ttl_probe(&args).await,
            "sessions-bench" => sessions_bench(&args).await,
            "sessions-outage" => sessions_outage(&args).await,
            "sessions-outage-report" => sessions_outage_report(&args),
            "revoke-preload" => revoke_preload(&args).await,
            "revoke-listen" => revoke_listen(&args).await,
            "revoke-emit" => revoke_emit(&args).await,
            "revoke-report" => revoke_report(&args),
            "cache-writer" => cache_writer(&args).await,
            "cache-reader" => cache_reader(&args).await,
            "cache-report" => cache_report(&args),
            "edge" => edge(&args).await,
            "rl-report" => rl_report(&args),
            other => Err(format!("unknown command {other:?}").into()),
        }
    })
}

// ------------------------------------------------------------------------------- ttl-probe

async fn ttl_probe(a: &Args) -> Res<()> {
    let n = nats("ttl-probe").await?;
    let prefix = a.s("prefix", "kn_probe");
    let info = n.client.server_info();
    println!("server_version={}", info.version);

    // (1) Bucket max_age as the idle timeout, with a sliding touch.
    let b =
        n.js.create_or_update_key_value(async_nats::jetstream::kv::Config {
            bucket: format!("{prefix}_maxage"),
            history: 1,
            max_age: Duration::from_secs(3),
            ..Default::default()
        })
        .await?;
    let mut w = b.watch_all().await?;
    let seen_ops = Arc::new(Mutex::new(Vec::<String>::new()));
    let so = seen_ops.clone();
    let watcher = tokio::spawn(async move {
        while let Some(Ok(e)) = w.next().await {
            so.lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(format!("{}:{:?}", e.key, e.operation));
        }
    });
    b.put("k", "v1".into()).await?;
    tokio::time::sleep(Duration::from_millis(2000)).await;
    b.put("k", "v2".into()).await?; // touch: slides the expiry
    tokio::time::sleep(Duration::from_millis(2000)).await;
    let alive_after_touch = b.get("k").await?.is_some(); // t=4 s, 2 s after the touch
    tokio::time::sleep(Duration::from_millis(1600)).await;
    let gone_after_idle = b.get("k").await?.is_none(); // t=5.6 s, 3.6 s after the touch
    tokio::time::sleep(Duration::from_millis(300)).await;
    let ops = seen_ops.lock().unwrap_or_else(|e| e.into_inner()).clone();
    println!(
        "bucket_max_age: alive_2s_after_touch={alive_after_touch} gone_3.6s_after_touch={gone_after_idle} watcher_saw={ops:?} (an expiry notification would show as a Delete/Purge)"
    );
    watcher.abort();

    // (2) A Nats-TTL header on a bucket without allow_msg_ttl.
    let t0 = Instant::now();
    let mut h = async_nats::HeaderMap::new();
    h.insert(async_nats::header::NATS_MESSAGE_TTL, "1");
    let r = match n
        .js
        .publish_with_headers(format!("$KV.{prefix}_maxage.ttl1"), h, "x".into())
        .await
    {
        Ok(f) => f
            .await
            .map(|ack| format!("accepted seq={}", ack.sequence))
            .unwrap_or_else(|e| format!("rejected: {e}")),
        Err(e) => format!("publish error: {e}"),
    };
    tokio::time::sleep(Duration::from_millis(2500)).await;
    let still = b.get("ttl1").await?.is_some();
    println!(
        "ttl_header_without_allow_msg_ttl: {r}; present_after_2.5s={still} ({:?})",
        t0.elapsed()
    );

    // (3) Per-key TTL bucket (limit_markers -> allow_msg_ttl + subject delete markers).
    match n
        .js
        .create_or_update_key_value(async_nats::jetstream::kv::Config {
            bucket: format!("{prefix}_perkey"),
            history: 1,
            limit_markers: Some(Duration::from_secs(1)),
            ..Default::default()
        })
        .await
    {
        Err(e) => println!("per_key_bucket: create failed: {e}"),
        Ok(p) => {
            let st = p.status().await?;
            println!(
                "per_key_bucket: created; server reports allow_msg_ttl={} subject_delete_marker_ttl={:?}",
                st.info.config.allow_message_ttl, st.info.config.subject_delete_marker_ttl
            );
            let mut w = p.watch_all().await?;
            let seen = Arc::new(Mutex::new(Vec::<String>::new()));
            let so = seen.clone();
            let watcher = tokio::spawn(async move {
                while let Some(Ok(e)) = w.next().await {
                    so.lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .push(format!("{}:{:?}", e.key, e.operation));
                }
            });
            let created = p
                .create_with_ttl("s", "v".into(), Duration::from_secs(2))
                .await;
            let long = p
                .create_with_ttl("l", "v".into(), Duration::from_secs(30))
                .await;
            tokio::time::sleep(Duration::from_millis(1000)).await;
            let at1 = p.get("s").await?.is_some();
            tokio::time::sleep(Duration::from_millis(2500)).await;
            let at35 = p.get("s").await?.is_some();
            let long_alive = p.get("l").await?.is_some();
            tokio::time::sleep(Duration::from_millis(1500)).await;
            let ops = seen.lock().unwrap_or_else(|e| e.into_inner()).clone();
            println!(
                "per_key_ttl: create_with_ttl={:?}/{:?} 2s-key present_at_1s={at1} present_at_3.5s={at35} 30s-key present_at_3.5s={long_alive} watcher_saw={ops:?}",
                created.as_ref().map(|_| "ok").map_err(|e| e.to_string()),
                long.as_ref().map(|_| "ok").map_err(|e| e.to_string()),
            );
            watcher.abort();
            let _ = n.js.delete_key_value(format!("{prefix}_perkey")).await;
        }
    }
    let _ = n.js.delete_key_value(format!("{prefix}_maxage")).await;
    Ok(())
}

// --------------------------------------------------------------------------- sessions-bench

async fn sessions_bench(a: &Args) -> Res<()> {
    let n = nats("sessions-bench").await?;
    let mode = if a.s("mode", "bucket") == "perkey" {
        TtlMode::PerKey
    } else {
        TtlMode::BucketPerClass
    };
    let prefix = a.s("prefix", "kn_sessb");
    let cfg = SessionConfig {
        mode,
        prefix: prefix.clone(),
        ..Default::default()
    };
    let store = Arc::new(SessionStore::ensure(&n.js, cfg).await?);
    let count: usize = a.n("n", 2000);
    let conc: usize = a.n("concurrency", 1);
    let preload: usize = a.n("preload", 0);
    let label = a.s("label", "bench");
    let out = a.req("out")?;

    // Preload: signed-in sessions of 1000 users (so user index lookups scan a real bucket).
    let users = 1000usize;
    futures::stream::iter(0..preload)
        .map(|i| {
            let s = store.clone();
            async move {
                s.sign_in(None, "tenant-a", &format!("user-{}", i % users))
                    .await
            }
        })
        .buffer_unordered(64)
        .for_each(|_| async {})
        .await;

    async fn timed<F, T>(f: F) -> (f64, bool, Option<T>)
    where
        F: std::future::Future<Output = kn_edge_state::Result<T>>,
    {
        let t = Instant::now();
        let r = f.await;
        let us = t.elapsed().as_secs_f64() * 1e6;
        match r {
            Ok(v) => (us, true, Some(v)),
            Err(_) => (us, false, None),
        }
    }

    let mut rows = Vec::new();
    // create (anonymous)
    let t_stage = Instant::now();
    let created: Vec<_> = futures::stream::iter(0..count)
        .map(|_| {
            let s = store.clone();
            async move { timed(s.create_anonymous(BTreeMap::new())).await }
        })
        .buffer_unordered(conc)
        .collect()
        .await;
    rows.push((
        "create (anonymous)",
        created.iter().map(|r| r.0).collect::<Vec<_>>(),
        created.iter().filter(|r| !r.1).count(),
        t_stage.elapsed(),
    ));
    let anon: Vec<_> = created.into_iter().filter_map(|r| r.2).collect();
    // sign-in: new signed-in key + delete the anonymous one (two writes)
    let t_stage = Instant::now();
    let signed: Vec<_> = futures::stream::iter(anon.into_iter().enumerate())
        .map(|(i, st)| {
            let s = store.clone();
            async move {
                timed(async {
                    s.sign_in(Some(&st), "tenant-b", &format!("bench-{}", i % 200))
                        .await
                })
                .await
            }
        })
        .buffer_unordered(conc)
        .collect()
        .await;
    rows.push((
        "sign-in (create + delete anon)",
        signed.iter().map(|r| r.0).collect(),
        signed.iter().filter(|r| !r.1).count(),
        t_stage.elapsed(),
    ));
    let signed: Vec<_> = signed.into_iter().filter_map(|r| r.2).collect();
    // read
    let t_stage = Instant::now();
    let reads: Vec<_> = futures::stream::iter(signed.iter().cloned())
        .map(|st| {
            let s = store.clone();
            async move { timed(async { s.read(&st.key).await }).await }
        })
        .buffer_unordered(conc)
        .collect()
        .await;
    let found = reads
        .iter()
        .filter(|r| matches!(r.2, Some(Some(_))))
        .count();
    rows.push((
        "read",
        reads.iter().map(|r| r.0).collect(),
        reads.iter().filter(|r| !r.1).count(),
        t_stage.elapsed(),
    ));
    // touch (CAS update)
    let t_stage = Instant::now();
    let touches: Vec<_> = futures::stream::iter(signed.iter().cloned())
        .map(|st| {
            let s = store.clone();
            async move { timed(async { s.touch(&st).await }).await }
        })
        .buffer_unordered(conc)
        .collect()
        .await;
    rows.push((
        "touch (CAS update, slides expiry)",
        touches.iter().map(|r| r.0).collect(),
        touches.iter().filter(|r| !r.1).count(),
        t_stage.elapsed(),
    ));
    // stale CAS: touching with the old revision again must conflict
    let stale = store.touch(&signed[0]).await;
    let stale_conflicts = matches!(stale, Err(kn_edge_state::Error::Conflict { .. }));
    // list a user's sessions (each bench-<k> has count/200 sessions)
    let t_stage = Instant::now();
    let lists: Vec<_> = futures::stream::iter(0..200usize)
        .map(|k| {
            let s = store.clone();
            async move {
                timed(async { s.sessions_of_user("tenant-b", &format!("bench-{k}")).await }).await
            }
        })
        .buffer_unordered(conc)
        .collect()
        .await;
    let listed: usize = lists
        .iter()
        .filter_map(|r| r.2.as_ref().map(Vec::len))
        .sum();
    rows.push((
        "list user's sessions (subject filter)",
        lists.iter().map(|r| r.0).collect(),
        lists.iter().filter(|r| !r.1).count(),
        t_stage.elapsed(),
    ));
    // revoke one
    let half = signed.len() / 2;
    let t_stage = Instant::now();
    let revokes: Vec<_> = futures::stream::iter(signed[..half].iter().cloned())
        .map(|st| {
            let s = store.clone();
            async move { timed(async { s.revoke(&st.key).await }).await }
        })
        .buffer_unordered(conc)
        .collect()
        .await;
    rows.push((
        "revoke (delete)",
        revokes.iter().map(|r| r.0).collect(),
        revokes.iter().filter(|r| !r.1).count(),
        t_stage.elapsed(),
    ));
    let after = store.read(&signed[0].key).await?.is_none();
    // sign out everywhere (list + delete each)
    let t_stage = Instant::now();
    let alls: Vec<_> =
        futures::stream::iter(0..200usize)
            .map(|k| {
                let s = store.clone();
                async move {
                    timed(async { s.revoke_user("tenant-b", &format!("bench-{k}")).await }).await
                }
            })
            .buffer_unordered(conc)
            .collect()
            .await;
    let ended: usize = alls.iter().filter_map(|r| r.2).sum();
    rows.push((
        "sign out everywhere (list + delete)",
        alls.iter().map(|r| r.0).collect(),
        alls.iter().filter(|r| !r.1).count(),
        t_stage.elapsed(),
    ));

    let mut md = String::new();
    for (op, v, errs, took) in &rows {
        let s = summarize(v);
        md.push_str(&format!(
            "| {label} | {op} | {} | {:.0} | {:.0} | {:.0} | {:.0} | {:.0} | {errs} |\n",
            s.n,
            s.p50,
            s.p90,
            s.p99,
            s.max,
            s.n as f64 / took.as_secs_f64()
        ));
    }
    append(&out, &md)?;
    println!(
        "{label}: read found {found}/{}; stale CAS conflicts={stale_conflicts}; listed {listed} sessions; revoked key read back absent={after}; sign-out-everywhere ended {ended} (expected {})",
        signed.len(),
        signed.len() - half
    );
    // Clean up the buckets so reruns start empty.
    for b in ["anon", "user", "ttl"] {
        let _ = n.js.delete_key_value(format!("{prefix}_{b}")).await;
    }
    Ok(())
}

// -------------------------------------------------------------------------- sessions-outage

async fn sessions_outage(a: &Args) -> Res<()> {
    let n = nats("sessions-outage").await?;
    let cfg = SessionConfig {
        prefix: a.s("prefix", "kn_sesso"),
        ..Default::default()
    };
    let store = Arc::new(SessionStore::ensure(&n.js, cfg).await?);
    let duration = Duration::from_secs(a.n("duration", 40));
    let rate: f64 = a.n("rate", 100.0);
    let log = writer(&a.req("log")?)?;
    let mut pool = Vec::new();
    for i in 0..200 {
        pool.push(store.sign_in(None, "tenant-o", &format!("o-{i}")).await?);
    }
    let pool = Arc::new(tokio::sync::Mutex::new(pool));
    let start = Instant::now();
    let mut iv = tokio::time::interval(Duration::from_secs_f64(1.0 / rate));
    iv.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let inflight = Arc::new(tokio::sync::Semaphore::new(64));
    while start.elapsed() < duration {
        iv.tick().await;
        let Ok(permit) = inflight.clone().acquire_owned().await else {
            break;
        };
        let (store, pool, log) = (store.clone(), pool.clone(), log.clone());
        tokio::spawn(async move {
            let _permit = permit;
            let idx = fastrand::usize(0..200);
            let cur = pool.lock().await[idx].clone();
            let t = Instant::now();
            let sent = now_ms();
            // A request: read the session, then touch it.
            let r = async {
                let st = store.read(&cur.key).await?;
                match st {
                    Some(st) => store.touch(&st).await.map(Some),
                    None => Ok(None),
                }
            }
            .await;
            let us = t.elapsed().as_micros();
            let (ok, what) = match &r {
                Ok(Some(_)) => (1, "ok".to_owned()),
                Ok(None) => (0, "missing".to_owned()),
                Err(e) => (0, e.to_string().replace(' ', "_")),
            };
            if let Ok(Some(st)) = r {
                pool.lock().await[idx] = st;
            }
            let mut w = log.lock().unwrap_or_else(|e| e.into_inner());
            let _ = writeln!(w, "{sent} {ok} {us} {what}");
        });
    }
    tokio::time::sleep(Duration::from_secs(2)).await;
    // Every pooled session must still exist (file storage, acked writes survive the restart).
    let mut readable = 0;
    for st in pool.lock().await.iter() {
        if matches!(store.read(&st.key).await, Ok(Some(_))) {
            readable += 1;
        }
    }
    let mut w = log.lock().unwrap_or_else(|e| e.into_inner());
    writeln!(w, "# readable_after {readable} 200")?;
    w.flush()?;
    println!("sessions-outage: readable after outage {readable}/200");
    Ok(())
}

fn sessions_outage_report(a: &Args) -> Res<()> {
    let rows = lines(&a.req("log")?)?;
    let outages: Vec<u64> = std::fs::read_to_string(a.req("outages")?)?
        .split_whitespace()
        .filter_map(|x| x.parse().ok())
        .collect();
    let readable = std::fs::read_to_string(a.req("log")?)?
        .lines()
        .find(|l| l.starts_with("# readable_after"))
        .unwrap_or("# readable_after ? ?")
        .to_owned();
    let mut ops: Vec<(u64, bool, f64, String)> = rows
        .iter()
        .filter(|r| r.len() >= 4)
        .filter_map(|r| {
            Some((
                r[0].parse().ok()?,
                r[1] == "1",
                r[2].parse::<f64>().ok()? / 1000.0,
                r[3].clone(),
            ))
        })
        .collect();
    ops.sort_by_key(|o| o.0);
    let mut out = String::new();
    let total = ops.len();
    let failed = ops.iter().filter(|o| !o.1).count();
    out.push_str(&format!(
        "ops={total} failed={failed}; {}\n",
        readable.trim_start_matches("# ")
    ));
    let mut kinds: BTreeMap<String, usize> = BTreeMap::new();
    for o in ops.iter().filter(|o| !o.1) {
        *kinds.entry(o.3.chars().take(60).collect()).or_default() += 1;
    }
    out.push_str(&format!("failure kinds: {kinds:?}\n"));
    for pair in outages.chunks(2) {
        if let [kill, start] = pair {
            let first_fail = ops
                .iter()
                .find(|o| o.0 + 1000 >= *kill && !o.1)
                .map(|o| o.0);
            let last_fail = ops
                .iter()
                .filter(|o| o.0 <= start + 30_000 && !o.1)
                .map(|o| o.0)
                .max();
            let first_ok_after = ops.iter().find(|o| o.0 >= *start && o.1).map(|o| o.0);
            let lat_before: Vec<f64> = ops
                .iter()
                .filter(|o| o.0 + 5000 < *kill && o.1)
                .map(|o| o.2)
                .collect();
            out.push_str(&format!(
                "outage kill={kill} start={start} ({} ms down): first failure at kill{:+} ms, last failure at start{:+} ms, first success at start{:+} ms; latency before (p50/p90/p99/max ms) {}\n",
                start - kill,
                first_fail.map(|f| f as i64 - *kill as i64).unwrap_or(0),
                last_fail.map(|f| f as i64 - *start as i64).unwrap_or(0),
                first_ok_after.map(|f| f as i64 - *start as i64).unwrap_or(-1),
                summarize(&lat_before).short(2)
            ));
        }
    }
    append(&a.req("out")?, &out)?;
    print!("{out}");
    Ok(())
}

// ------------------------------------------------------------------------------- revocation

fn rev_cfg(a: &Args) -> RevocationConfig {
    RevocationConfig {
        bucket: a.s("bucket", "kn_revocations"),
        ..Default::default()
    }
}

async fn revoke_preload(a: &Args) -> Res<()> {
    let n = nats("revoke-preload").await?;
    let store = Arc::new(RevocationStore::ensure(&n.js, rev_cfg(a)).await?);
    let count: usize = a.n("count", 10_000);
    let t = Instant::now();
    futures::stream::iter(0..count)
        .map(|i| {
            let s = store.clone();
            async move {
                if i % 2 == 0 {
                    s.revoke_pat(&format!("{:064x}", i)).await
                } else {
                    s.revoke_user("tenant-p", &format!("user-{i}")).await
                }
            }
        })
        .buffer_unordered(128)
        .for_each(|_| async {})
        .await;
    println!("revoke-preload: {count} markers in {:?}", t.elapsed());
    Ok(())
}

async fn revoke_listen(a: &Args) -> Res<()> {
    let id = a.req("id")?;
    let n = nats(&format!("revoke-listen-{id}")).await?;
    let cfg = rev_cfg(a);
    let kv = kn_edge_state::revocation::ensure_bucket(&n.js, &cfg).await?;
    let log = writer(&a.req("log")?)?;
    let l2 = log.clone();
    let t0 = Instant::now();
    let view = RevocationView::start(
        kv,
        n.state.clone(),
        cfg.max_age,
        Some(Box::new(move |key, marker, recv| {
            if marker.is_some() {
                let mut w = l2.lock().unwrap_or_else(|e| e.into_inner());
                let _ = writeln!(w, "{key} {recv}");
            }
        })),
    )
    .await;
    loop {
        let st = view.status().await;
        if st.synced || t0.elapsed() > Duration::from_secs(30) {
            let line = format!(
                "# synced={} after_ms={} entries={}",
                st.synced, st.synced_after_ms, st.entries
            );
            {
                let mut w = log.lock().unwrap_or_else(|e| e.into_inner());
                w.write_all(format!("{line}\n").as_bytes())?;
                // Flushed before the ready file appears, so the script can read it.
                w.flush()?;
            }
            println!("{id}: {line}");
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    // Signal readiness for the script.
    if let Some(ready) = a.kv.get("ready") {
        std::fs::write(ready, "1")?;
    }
    let duration = Duration::from_secs(a.n("duration", 60));
    let deadline = Instant::now() + duration;
    while Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(200)).await;
        log.lock().unwrap_or_else(|e| e.into_inner()).flush()?;
    }
    let st = view.status().await;
    let mut w = log.lock().unwrap_or_else(|e| e.into_inner());
    writeln!(
        w,
        "# end entries={} last_revision={} resubscribes={}",
        st.entries, st.last_revision, st.resubscribes
    )?;
    // A lookup check on the request path: the hottest operation of the whole design.
    w.flush()?;
    Ok(())
}

async fn revoke_emit(a: &Args) -> Res<()> {
    let n = nats("revoke-emit").await?;
    let store = Arc::new(RevocationStore::ensure(&n.js, rev_cfg(a)).await?);
    let count: usize = a.n("count", 1000);
    let rate: f64 = a.n("rate", 50.0);
    let conc: usize = a.n("concurrency", 1);
    let tag = a.s("tag", "e");
    let retry = a.flag("retry");
    let log = writer(&a.req("log")?)?;
    let mut iv = tokio::time::interval(Duration::from_secs_f64(1.0 / rate));
    iv.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Burst);
    let sem = Arc::new(tokio::sync::Semaphore::new(conc));
    let mut tasks = Vec::new();
    for i in 0..count {
        if conc == 1 || rate < 100_000.0 {
            iv.tick().await;
        }
        let Ok(permit) = sem.clone().acquire_owned().await else {
            break;
        };
        let (store, log, tag) = (store.clone(), log.clone(), tag.clone());
        tasks.push(tokio::spawn(async move {
            let _p = permit;
            let key = format!("pat.{tag}{i:060x}");
            let sent = now_us();
            let marker = Marker {
                revoked_at_ms: sent / 1000,
            };
            let mut attempts = 0u32;
            // `--retry` stands in for the outbox: keep trying until NATS takes the write.
            let ack = loop {
                attempts += 1;
                match store.put(&key, marker).await {
                    Ok(_) => break Some(now_us()),
                    Err(_) if retry => tokio::time::sleep(Duration::from_millis(100)).await,
                    Err(_) => break None,
                }
            };
            let mut w = log.lock().unwrap_or_else(|e| e.into_inner());
            let _ = writeln!(
                w,
                "{key} {sent} {} {attempts}",
                ack.map(|x| x as i64).unwrap_or(-1)
            );
        }));
    }
    for t in tasks {
        let _ = t.await;
    }
    log.lock().unwrap_or_else(|e| e.into_inner()).flush()?;
    Ok(())
}

fn revoke_report(a: &Args) -> Res<()> {
    let emit = lines(&a.req("emit")?)?;
    let sent: HashMap<String, (u64, i64, u32)> = emit
        .iter()
        .filter(|r| r.len() >= 4)
        .filter_map(|r| {
            Some((
                r[0].clone(),
                (r[1].parse().ok()?, r[2].parse().ok()?, r[3].parse().ok()?),
            ))
        })
        .collect();
    let acked: Vec<f64> = sent
        .values()
        .filter(|v| v.1 >= 0)
        .map(|v| (v.1 as u64 - v.0) as f64 / 1000.0)
        .collect();
    let retried = sent.values().filter(|v| v.2 > 1).count();
    let label = a.s("label", "revocation");
    let mut all = Vec::new();
    let mut out = String::new();
    for path in a.req("listen")?.split(',') {
        let rows = lines(path)?;
        let mut lat = Vec::new();
        let mut seen = 0;
        for r in rows.iter().filter(|r| r.len() >= 2) {
            if let (Some(s), Ok(recv)) = (sent.get(&r[0]), r[1].parse::<u64>()) {
                // Revocation intent (first attempt) -> applied in this edge's view, in ms.
                lat.push(recv.saturating_sub(s.0) as f64 / 1000.0);
                seen += 1;
            }
        }
        let s = summarize(&lat);
        out.push_str(&format!(
            "| {label} | {} | {}/{} | {:.2} | {:.2} | {:.2} | {:.2} |\n",
            std::path::Path::new(path)
                .file_name()
                .and_then(|f| f.to_str())
                .unwrap_or(path),
            seen,
            sent.len(),
            s.p50,
            s.p90,
            s.p99,
            s.max
        ));
        all.extend(lat);
    }
    let s = summarize(&all);
    let ack = summarize(&acked);
    out.push_str(&format!(
        "| {label} | **all listeners** | {} samples | {:.2} | {:.2} | {:.2} | {:.2} |\n",
        s.n, s.p50, s.p90, s.p99, s.max
    ));
    out.push_str(&format!(
        "| {label} | (writer put->ack) | {} acked, {} retried | {:.2} | {:.2} | {:.2} | {:.2} |\n",
        ack.n, retried, ack.p50, ack.p90, ack.p99, ack.max
    ));
    append(&a.req("out")?, &out)?;
    print!("{out}");
    Ok(())
}

// ------------------------------------------------------------------------------------ cache

fn read_version(path: &str) -> (u64, u64) {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|s| {
            let mut it = s.split_whitespace();
            Some((it.next()?.parse().ok()?, it.next()?.parse().ok()?))
        })
        .unwrap_or((0, 0))
}

async fn cache_writer(a: &Args) -> Res<()> {
    let n = nats("cache-writer").await?;
    let file = a.req("file")?;
    let every = Duration::from_millis(a.n("interval-ms", 250));
    let duration = Duration::from_secs(a.n("duration", 30));
    let log = writer(&a.req("log")?)?;
    let start = Instant::now();
    let mut version = read_version(&file).0;
    let mut iv = tokio::time::interval(every);
    while start.elapsed() < duration {
        iv.tick().await;
        version += 1;
        // The "commit": the source of truth (a file here, Postgres in production) changes first.
        let commit = now_ms();
        let tmp = format!("{file}.tmp");
        std::fs::write(&tmp, format!("{version} {commit}"))?;
        std::fs::rename(&tmp, &file)?;
        let ok = tokio::time::timeout(
            Duration::from_millis(500),
            publish_invalidation(&n.client, "ident", "k1"),
        )
        .await
        .map(|r| r.is_ok())
        .unwrap_or(false);
        let mut w = log.lock().unwrap_or_else(|e| e.into_inner());
        writeln!(w, "{version} {commit} {}", u8::from(ok))?;
    }
    log.lock().unwrap_or_else(|e| e.into_inner()).flush()?;
    Ok(())
}

async fn cache_reader(a: &Args) -> Res<()> {
    let id = a.req("id")?;
    let n = nats(&format!("cache-reader-{id}")).await?;
    let file = a.req("file")?;
    let ttl = Duration::from_millis(a.n("ttl-ms", 2000));
    let duration = Duration::from_secs(a.n("duration", 30));
    let log = writer(&a.req("log")?)?;
    let cache: InvalidatingCache<(u64, u64)> = InvalidatingCache::new("ident", 10_000, ttl);
    if !a.flag("no-invalidation") {
        cache
            .start_invalidation(n.client.clone(), n.state.clone())
            .await?;
    }
    let start = Instant::now();
    let mut last = 0u64;
    let mut iv = tokio::time::interval(Duration::from_millis(1));
    iv.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut reads = 0u64;
    while start.elapsed() < duration {
        iv.tick().await;
        let f = file.clone();
        let (v, _) = cache.get_with("k1", async move { read_version(&f) }).await;
        reads += 1;
        if v != last {
            last = v;
            let mut w = log.lock().unwrap_or_else(|e| e.into_inner());
            writeln!(w, "{v} {}", now_ms())?;
        }
    }
    let s = &cache.stats;
    let mut w = log.lock().unwrap_or_else(|e| e.into_inner());
    writeln!(
        w,
        "# reads={reads} loads={} invalidations={} flushes={}",
        s.loads.load(std::sync::atomic::Ordering::Relaxed),
        s.invalidations.load(std::sync::atomic::Ordering::Relaxed),
        s.flushes.load(std::sync::atomic::Ordering::Relaxed)
    )?;
    w.flush()?;
    Ok(())
}

fn cache_report(a: &Args) -> Res<()> {
    let commits: Vec<(u64, u64, bool)> = lines(&a.req("writer")?)?
        .iter()
        .filter(|r| r.len() >= 3)
        .filter_map(|r| Some((r[0].parse().ok()?, r[1].parse().ok()?, r[2] == "1")))
        .collect();
    let label = a.s("label", "cache");
    let ttl: f64 = a.n("ttl-ms", 2000.0);
    let mut out = String::new();
    for path in a.req("readers")?.split(',') {
        let obs: Vec<(u64, u64)> = lines(path)?
            .iter()
            .filter(|r| r.len() >= 2)
            .filter_map(|r| Some((r[0].parse().ok()?, r[1].parse().ok()?)))
            .collect();
        let stats_line = std::fs::read_to_string(path)?
            .lines()
            .find(|l| l.starts_with("# reads"))
            .unwrap_or("")
            .trim_start_matches("# ")
            .to_owned();
        let mut stale = Vec::new();
        let mut stale_lost = Vec::new();
        for (v, c, published) in &commits {
            // First observation of this version or a newer one.
            if let Some((_, at)) = obs.iter().find(|(ov, at)| ov >= v && *at + 5 >= *c) {
                let d = at.saturating_sub(*c) as f64;
                if *published {
                    stale.push(d)
                } else {
                    stale_lost.push(d)
                }
            }
        }
        let s = summarize(&stale);
        let sl = summarize(&stale_lost);
        let worst = s.max.max(sl.max);
        out.push_str(&format!(
            "| {label} | {} | {} | {:.1} / {:.1} / {:.1} / {:.1} | {} | {} | {} |\n",
            std::path::Path::new(path)
                .file_name()
                .and_then(|f| f.to_str())
                .unwrap_or(path),
            s.n,
            s.p50,
            s.p90,
            s.p99,
            s.max,
            if sl.n > 0 {
                format!("{} commits, max {:.0} ms", sl.n, sl.max)
            } else {
                "-".into()
            },
            if worst <= ttl + 50.0 { "yes" } else { "**no**" },
            stats_line
        ));
    }
    append(&a.req("out")?, &out)?;
    print!("{out}");
    Ok(())
}

// ------------------------------------------------------------------------------- edge + plan

#[derive(Debug, Clone, Deserialize)]
struct Plan {
    api_calls_per_day: HashMap<String, u64>,
    #[serde(default = "default_share")]
    user_share: f64,
    /// "window" or seconds.
    burst: Json,
    #[serde(default)]
    ip_paths: Option<String>,
    #[serde(default)]
    exempt: Option<String>,
    flows: BTreeMap<String, Flow>,
    /// replica id -> flow -> [[from_s, to_s, rate]]
    rates: BTreeMap<String, BTreeMap<String, Vec<[f64; 3]>>>,
    duration_s: f64,
    #[serde(default)]
    checks: Vec<Check>,
    #[serde(default)]
    burst_guard: Option<bool>,
}

fn default_share() -> f64 {
    policy::DEFAULT_USER_SHARE
}

#[derive(Debug, Clone, Deserialize)]
struct Flow {
    kind: String,
    #[serde(default)]
    tenant: Option<String>,
    #[serde(default)]
    user: Option<String>,
    #[serde(default)]
    users: Option<usize>,
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    ip: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct Check {
    name: String,
    flows: Vec<String>,
    /// "tenant:<t>" | "user:<t>" | "ip:<path>" | "none"
    budget: String,
    /// Absolute seconds [from, to) instead of 1-minute windows.
    #[serde(default)]
    span: Option<[f64; 2]>,
    /// Report only, never fails the run (a baseline that is expected to miss).
    #[serde(default)]
    informational: bool,
    /// The span starts from full buckets: the cap includes the configured burst.
    #[serde(default)]
    with_burst: bool,
}

impl Plan {
    fn load(path: &str) -> Res<Self> {
        Ok(serde_json::from_str(&std::fs::read_to_string(path)?)?)
    }
    fn policy(&self) -> EdgePolicy {
        let burst = match &self.burst {
            Json::Number(n) => BurstPolicy::Seconds(n.as_f64().unwrap_or(10.0)),
            _ => BurstPolicy::Window,
        };
        EdgePolicy {
            api_calls_per_day: self.api_calls_per_day.clone(),
            user_share: self.user_share,
            burst,
            ip_paths: IpPathBudgets::parse(
                self.ip_paths.as_deref().unwrap_or(policy::DEFAULT_IP_PATHS),
            ),
            exempt: ExemptCidrs::parse(self.exempt.as_deref().unwrap_or("")),
            burst_guard: self.burst_guard.unwrap_or(true),
        }
    }
    /// (per-minute budget, burst, rate/s) for a check's budget spec.
    fn budget(&self, spec: &str) -> Option<Limit> {
        let p = self.policy();
        let (kind, arg) = spec.split_once(':').unwrap_or((spec, ""));
        match kind {
            "tenant" => Some(p.tenant_limit(arg)),
            "user" => p.user_limit(arg),
            "ip" => p
                .ip_paths
                .matching(arg)
                .map(|(_, b)| Limit::new(b, policy::IP_WINDOW, p.burst)),
            _ => None,
        }
    }
}

fn poisson(lambda: f64) -> u64 {
    if lambda <= 0.0 {
        return 0;
    }
    if lambda < 30.0 {
        let limit = (-lambda).exp();
        let (mut k, mut p) = (0u64, 1.0f64);
        loop {
            p *= fastrand::f64();
            if p <= limit {
                return k;
            }
            k += 1;
        }
    }
    let u1 = fastrand::f64().max(1e-12);
    let u2 = fastrand::f64();
    let z = (-2.0 * u1.ln()).sqrt() * (2.0 * std::f64::consts::PI * u2).cos();
    (lambda + lambda.sqrt() * z).round().max(0.0) as u64
}

fn rate_at(sched: &[[f64; 3]], t: f64) -> f64 {
    sched
        .iter()
        .find(|s| t >= s[0] && t < s[1])
        .map(|s| s[2])
        .unwrap_or(0.0)
}

async fn edge(a: &Args) -> Res<()> {
    let id = a.req("id")?;
    let plan = Plan::load(&a.req("plan")?)?;
    let mode = match a.s("mode", "sync").as_str() {
        "local" => SplitMode::Local,
        "static" => SplitMode::Static,
        _ => SplitMode::Sync,
    };
    let start_ms: u64 = a.req("start-ms")?.parse()?;
    // `--until` < duration: leave gracefully at that time (deletes the heartbeat key).
    let until: f64 = a.n("until", plan.duration_s).min(plan.duration_s);
    let n = nats(&format!("edge-{id}")).await?;
    let cluster = Cluster::join(
        &n.js,
        n.state.clone(),
        ClusterConfig::new(&a.s("cluster", "c"), &id),
    )
    .await?;
    let edge = EdgeLimiter::new(plan.policy(), mode, Some(cluster.clone()));
    let sync = edge.start_sync();
    let my_rates = plan.rates.get(&id).cloned().unwrap_or_default();
    let flows: Vec<(String, Flow, Vec<[f64; 3]>)> = plan
        .flows
        .iter()
        .filter_map(|(name, f)| {
            my_rates
                .get(name)
                .map(|s| (name.clone(), f.clone(), s.clone()))
        })
        .collect();
    let log = writer(&a.req("log")?)?;
    // Per flow: the limiter key whose share is logged.
    let share_key = |f: &Flow| -> String {
        match f.kind.as_str() {
            "ip" => {
                let p = plan.policy();
                let path = f.path.clone().unwrap_or_default();
                let prefix = p
                    .ip_paths
                    .matching(&path)
                    .map(|(p, _)| p.to_owned())
                    .unwrap_or_default();
                policy::ip_key(&prefix, f.ip.as_deref().unwrap_or(""))
            }
            _ => match (&f.user, f.users) {
                (Some(u), _) => policy::user_key(f.tenant.as_deref().unwrap_or(""), u),
                _ => policy::tenant_key(f.tenant.as_deref().unwrap_or("")),
            },
        }
    };
    let keys: Vec<String> = flows.iter().map(|(_, f, _)| share_key(f)).collect();
    let mut counts: Vec<(u64, u64)> = vec![(0, 0); flows.len()];
    let mut cur_sec: i64 = -1;
    let mut last = Instant::now();
    let mut iv = tokio::time::interval(Duration::from_millis(5));
    iv.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        iv.tick().await;
        let now = now_ms();
        if now < start_ms {
            last = Instant::now();
            continue;
        }
        let t = (now - start_ms) as f64 / 1000.0;
        if t >= until {
            break;
        }
        let sec = t.floor() as i64;
        if sec != cur_sec {
            if cur_sec >= 0 {
                let mut w = log.lock().unwrap_or_else(|e| e.into_inner());
                for (i, (name, _, _)) in flows.iter().enumerate() {
                    let share = edge.share_of(&keys[i]).unwrap_or(f64::NAN);
                    writeln!(
                        w,
                        "{cur_sec} {name} {} {} {share:.4}",
                        counts[i].0, counts[i].1
                    )?;
                }
                w.flush()?;
            }
            counts.iter_mut().for_each(|c| *c = (0, 0));
            cur_sec = sec;
        }
        let dt = last.elapsed().as_secs_f64();
        last = Instant::now();
        for (i, (_, f, sched)) in flows.iter().enumerate() {
            let k = poisson(rate_at(sched, t) * dt);
            for _ in 0..k {
                let v = match f.kind.as_str() {
                    "ip" => edge.check_public(
                        f.path.as_deref().unwrap_or("/"),
                        f.ip.as_deref().unwrap_or("0.0.0.0"),
                    ),
                    _ => {
                        let user = match (&f.user, f.users) {
                            (Some(u), _) => Some(u.clone()),
                            (None, Some(n)) if n > 0 => {
                                Some(format!("u{}@example.test", fastrand::usize(0..n)))
                            }
                            _ => None,
                        };
                        edge.check_request(
                            f.tenant.as_deref().unwrap_or(""),
                            user.as_deref(),
                            f.ip.as_deref().unwrap_or("198.51.100.10"),
                        )
                    }
                };
                counts[i].0 += 1;
                if v.allowed() {
                    counts[i].1 += 1;
                }
            }
        }
    }
    // The last complete second is still in `counts` (it is written on the next second's tick).
    if cur_sec >= 0 {
        let mut w = log.lock().unwrap_or_else(|e| e.into_inner());
        for (i, (name, _, _)) in flows.iter().enumerate() {
            let share = edge.share_of(&keys[i]).unwrap_or(f64::NAN);
            writeln!(
                w,
                "{cur_sec} {name} {} {} {share:.4}",
                counts[i].0, counts[i].1
            )?;
        }
        w.flush()?;
    }
    sync.abort();
    edge.leave().await;
    let fails = cluster
        .put_failures
        .load(std::sync::atomic::Ordering::Relaxed);
    let restarts = cluster
        .watch_restarts
        .load(std::sync::atomic::Ordering::Relaxed);
    let mut w = log.lock().unwrap_or_else(|e| e.into_inner());
    writeln!(w, "# heartbeat_put_failures {fails}")?;
    writeln!(w, "# watch_restarts {restarts}")?;
    w.flush()?;
    Ok(())
}

fn rl_report(a: &Args) -> Res<()> {
    let plan = Plan::load(&a.req("plan")?)?;
    let label = a.s("label", "rl");
    let warmup: usize = a.n("warmup", 1);
    // Baselines (local / static split) are expected to miss: report, never fail.
    let all_informational = a.flag("informational");
    // flow -> sec -> (offered, accepted) summed over replicas
    let mut per: HashMap<String, BTreeMap<i64, (u64, u64)>> = HashMap::new();
    for path in a.req("logs")?.split(',').filter(|p| !p.is_empty()) {
        for r in lines(path)? {
            if r.len() < 4 {
                continue;
            }
            let (Ok(sec), Ok(off), Ok(acc)) = (
                r[0].parse::<i64>(),
                r[2].parse::<u64>(),
                r[3].parse::<u64>(),
            ) else {
                continue;
            };
            let e = per
                .entry(r[1].clone())
                .or_default()
                .entry(sec)
                .or_insert((0, 0));
            e.0 += off;
            e.1 += acc;
        }
    }
    let mut out = String::new();
    let mut failed = false;
    for c in &plan.checks {
        let limit = plan.budget(&c.budget);
        let sum = |from: f64, to: f64| -> (u64, u64) {
            let mut t = (0, 0);
            for f in &c.flows {
                if let Some(m) = per.get(f) {
                    for (s, (o, ac)) in m.range(from as i64..to as i64) {
                        let _ = s;
                        t.0 += o;
                        t.1 += ac;
                    }
                }
            }
            t
        };
        // What one ideal, central GCRA would admit for the fleet's arrivals, per second: full at
        // t=0, refilled at the budget rate, holding at most the burst. Comparing against
        // `rate * span` alone ignores capacity saved while a flow was idle (a window-sized burst
        // refills during a pause and is then legitimately spent).
        let reference: Option<BTreeMap<i64, f64>> = limit.map(|l| {
            let mut offered: BTreeMap<i64, u64> = BTreeMap::new();
            for f in &c.flows {
                if let Some(m) = per.get(f) {
                    for (s, (o, _)) in m {
                        *offered.entry(*s).or_default() += o;
                    }
                }
            }
            let (rate, burst) = (l.rate_per_sec(), l.burst as f64);
            let mut tokens = burst;
            let mut out = BTreeMap::new();
            for s in 0..plan.duration_s.ceil() as i64 {
                let avail = tokens + rate;
                let a = (offered.get(&s).copied().unwrap_or(0) as f64).min(avail);
                tokens = (avail - a).min(burst);
                out.insert(s, a);
            }
            out
        });
        let windows: Vec<(f64, f64, bool)> = match c.span {
            Some([f, t]) => vec![(f, t, false)],
            None => (0..(plan.duration_s / 60.0).floor() as usize)
                .map(|i| (i as f64 * 60.0, (i + 1) as f64 * 60.0, i < warmup))
                .collect(),
        };
        let mut worst: f64 = 0.0;
        for (from, to, warm) in windows {
            let (off, acc) = sum(from, to);
            let secs = to - from;
            let (expected, denom, budget_s) = match (limit, &reference) {
                (Some(l), Some(r)) => {
                    let cap =
                        l.rate_per_sec() * secs + if c.with_burst { l.burst as f64 } else { 0.0 };
                    let exp: f64 = r.range(from as i64..to as i64).map(|(_, a)| a).sum();
                    // Error relative to the budget in the span (with the burst when it counts).
                    (exp, cap, format!("{:.0}", cap))
                }
                _ => (off as f64, (off as f64).max(1.0), "-".into()),
            };
            let err = (acc as f64 - expected) / denom * 100.0;
            let ok = err.abs() <= 10.0;
            if !warm {
                worst = if err.abs() > worst.abs() { err } else { worst };
                if !ok && !c.informational && !all_informational {
                    failed = true;
                }
            }
            out.push_str(&format!(
                "| {label} | {} | {:.0}-{:.0} s{} | {off} | {acc} | {budget_s} | {expected:.0} | {err:+.1} % | {} |\n",
                c.name,
                from,
                to,
                if warm { " (warm-up)" } else { "" },
                if warm || c.informational || all_informational { "n/a".to_owned() } else if ok { "ok".to_owned() } else { "**FAIL**".to_owned() }
            ));
        }
        println!(
            "{label} / {}: worst steady-state error {worst:+.1} %",
            c.name
        );
    }
    append(&a.req("out")?, &out)?;
    // A baseline is expected to miss its budget; it gets no pass/fail verdict.
    let verdict = if all_informational {
        "n/a (baseline)"
    } else if failed {
        "FAIL"
    } else {
        "PASS"
    };
    println!("{label}: {verdict}");
    if let Some(v) = a.kv.get("verdict") {
        append(v, &format!("{label} {verdict}\n"))?;
    }
    let _ = now_us();
    Ok(())
}
