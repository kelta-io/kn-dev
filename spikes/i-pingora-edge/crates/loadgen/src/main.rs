//! Spike (i) load generator.
//!
//! `spike-i-load --target 127.0.0.1:8080 [--duration-s 20] [--conns 32] [--rps 0]
//!   [--path /api/public/x] [--close-every 2] [--slow-every 0] [--ws 0 --ws-path /ws/echo
//!   --ws-interval-ms 250] [--sse 0 --sse-path /api/sse?n=0&interval_ms=200]`
//!
//! Short requests: `conns` workers over HTTP/1.1. Every `close-every`-th worker opens a new
//! connection per request (stresses accept); the others keep their connection alive. A GET
//! that fails on a *reused* keep-alive connection before any response byte is retried once on
//! a fresh connection, as Traefik / Go's transport / browsers do; those are counted apart.
//! Long-lived: `ws` WebSocket clients (echo round trips) and `sse` SSE readers; a connection
//! that ends before the run does is counted as dropped and reconnected.
//! Prints one JSON summary.

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use bytes::Bytes;
use futures_util::{SinkExt, StreamExt};
use hdrhistogram::Histogram;
use http_body_util::{BodyExt, Empty};
use hyper::client::conn::http1::SendRequest;
use hyper_util::rt::TokioIo;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::Mutex;
use tokio_tungstenite::tungstenite::Message;

#[derive(Clone)]
struct Args {
    target: SocketAddr,
    duration: Duration,
    conns: usize,
    rps: u64,
    path: String,
    close_every: usize,
    slow_every: u64,
    ws: usize,
    ws_path: String,
    ws_interval: Duration,
    ws_first_delay: Duration,
    sse: usize,
    sse_path: String,
    auth: Option<String>,
}

fn parse() -> Args {
    let a: Vec<String> = std::env::args().collect();
    let mut x = Args {
        target: "127.0.0.1:8080".parse().unwrap_or_else(|_| unreachable!()),
        duration: Duration::from_secs(20),
        conns: 32,
        rps: 0,
        path: "/api/public/x".into(),
        close_every: 2,
        slow_every: 0,
        ws: 0,
        ws_path: "/ws/echo".into(),
        ws_interval: Duration::from_millis(250),
        ws_first_delay: Duration::ZERO,
        sse: 0,
        sse_path: "/api/sse?n=0&interval_ms=200".into(),
        auth: None,
    };
    let mut i = 1;
    while i < a.len() {
        let v = a.get(i + 1).cloned().unwrap_or_default();
        match a[i].as_str() {
            "--target" => x.target = v.parse().expect("target"),
            "--duration-s" => x.duration = Duration::from_secs_f64(v.parse().expect("duration")),
            "--conns" => x.conns = v.parse().expect("conns"),
            "--rps" => x.rps = v.parse().expect("rps"),
            "--path" => x.path = v,
            "--close-every" => x.close_every = v.parse().expect("close-every"),
            "--slow-every" => x.slow_every = v.parse().expect("slow-every"),
            "--ws" => x.ws = v.parse().expect("ws"),
            "--ws-path" => x.ws_path = v,
            "--ws-interval-ms" => x.ws_interval = Duration::from_millis(v.parse().expect("ms")),
            "--ws-first-delay-ms" => x.ws_first_delay = Duration::from_millis(v.parse().expect("ms")),
            "--sse" => x.sse = v.parse().expect("sse"),
            "--sse-path" => x.sse_path = v,
            "--auth" => x.auth = Some(v),
            o => panic!("unknown arg {o}"),
        }
        i += 2;
    }
    x
}

#[derive(Default)]
struct Counters {
    ok: AtomicU64,
    slow_ok: AtomicU64,
    status_err: AtomicU64,
    connect_err: AtomicU64,
    req_err: AtomicU64,
    stale_retried: AtomicU64,
    stale_retry_failed: AtomicU64,
    ws_opened: AtomicU64,
    ws_connect_err: AtomicU64,
    ws_dropped: AtomicU64,
    ws_msgs: AtomicU64,
    ws_msg_timeouts: AtomicU64,
    sse_opened: AtomicU64,
    sse_connect_err: AtomicU64,
    sse_dropped: AtomicU64,
    sse_events: AtomicU64,
}

struct Shared {
    c: Counters,
    start: Instant,
    end: Instant,
    lat: Mutex<Histogram<u64>>,
    ws_rtt: Mutex<Histogram<u64>>,
    /// (ms offset, kind)
    events: Mutex<Vec<(u64, String)>>,
    details: Mutex<Vec<(u64, String)>>,
}

impl Shared {
    async fn detail(&self, d: &str) {
        let t = self.start.elapsed().as_millis() as u64;
        let mut v = self.details.lock().await;
        if v.len() < 50 {
            v.push((t, d.to_string()));
        }
    }

    async fn event(&self, kind: &str) {
        let t = self.start.elapsed().as_millis() as u64;
        self.events.lock().await.push((t, kind.to_string()));
    }
}

async fn connect(addr: SocketAddr) -> std::io::Result<SendRequest<Empty<Bytes>>> {
    let s = TcpStream::connect(addr).await?;
    s.set_nodelay(true)?;
    let (send, conn) = hyper::client::conn::http1::handshake(TokioIo::new(s))
        .await
        .map_err(std::io::Error::other)?;
    tokio::spawn(conn);
    Ok(send)
}

fn request(a: &Args, path: &str) -> http::Request<Empty<Bytes>> {
    let mut b = http::Request::get(path).header("host", "localhost");
    if let Some(t) = &a.auth {
        b = b.header("authorization", format!("Bearer {t}"));
    }
    b.body(Empty::new()).unwrap_or_else(|_| unreachable!())
}

enum Outcome {
    Ok(u16),
    /// failed on a reused connection before any response: safe to retry a GET
    Stale,
    Err(String),
}

async fn one(send: &mut SendRequest<Empty<Bytes>>, req: http::Request<Empty<Bytes>>, reused: bool) -> Outcome {
    if let Err(e) = send.ready().await {
        return if reused { Outcome::Stale } else { Outcome::Err(format!("ready:{e}")) };
    }
    match send.send_request(req).await {
        Ok(resp) => {
            let st = resp.status().as_u16();
            match resp.into_body().collect().await {
                Ok(_) => Outcome::Ok(st),
                Err(e) => Outcome::Err(format!("body:{e}")),
            }
        }
        Err(e) if reused && (e.is_canceled() || e.is_incomplete_message()) => Outcome::Stale,
        Err(e) => Outcome::Err(format!("send(reused={reused}):{e:?}")),
    }
}

async fn http_worker(id: usize, a: Args, sh: Arc<Shared>) {
    let keepalive = a.close_every == 0 || !id.is_multiple_of(a.close_every);
    let per_worker_gap = if a.rps > 0 {
        Some(Duration::from_secs_f64(a.conns as f64 / a.rps as f64))
    } else {
        None
    };
    let mut next = Instant::now();
    let mut send: Option<SendRequest<Empty<Bytes>>> = None;
    let mut reused = false;
    let mut n: u64 = 0;
    while Instant::now() < sh.end {
        if let Some(g) = per_worker_gap {
            next += g;
            if let Some(d) = next.checked_duration_since(Instant::now()) {
                tokio::time::sleep(d).await;
            }
        }
        n += 1;
        let slow = a.slow_every > 0 && n.is_multiple_of(a.slow_every);
        let path = if slow { "/api/slow?ms=1500".to_string() } else { a.path.clone() };
        if send.as_ref().is_none_or(|s| s.is_closed()) {
            match connect(a.target).await {
                Ok(s) => {
                    send = Some(s);
                    reused = false;
                }
                Err(_) => {
                    sh.c.connect_err.fetch_add(1, Ordering::Relaxed);
                    sh.event("connect_err").await;
                    tokio::time::sleep(Duration::from_millis(10)).await;
                    continue;
                }
            }
        }
        let t = Instant::now();
        let Some(s) = send.as_mut() else { continue };
        let mut out = one(s, request(&a, &path), reused).await;
        if matches!(out, Outcome::Stale) {
            sh.c.stale_retried.fetch_add(1, Ordering::Relaxed);
            sh.event("stale_retry").await;
            out = match connect(a.target).await {
                Ok(mut s2) => {
                    let o = one(&mut s2, request(&a, &path), false).await;
                    send = Some(s2);
                    o
                }
                Err(e) => Outcome::Err(format!("reconnect:{e}")),
            };
            if !matches!(out, Outcome::Ok(_)) {
                sh.c.stale_retry_failed.fetch_add(1, Ordering::Relaxed);
            }
        }
        match out {
            Outcome::Ok(st) if (200..300).contains(&st) => {
                if slow {
                    sh.c.slow_ok.fetch_add(1, Ordering::Relaxed);
                } else {
                    sh.c.ok.fetch_add(1, Ordering::Relaxed);
                    let us = t.elapsed().as_micros() as u64;
                    let _ = sh.lat.lock().await.record(us.max(1));
                }
            }
            Outcome::Ok(st) => {
                sh.c.status_err.fetch_add(1, Ordering::Relaxed);
                sh.event(&format!("status_{st}")).await;
            }
            Outcome::Err(why) => {
                sh.c.req_err.fetch_add(1, Ordering::Relaxed);
                sh.event("req_err").await;
                sh.detail(&format!("{}{why}", if slow { "slow:" } else { "" })).await;
                send = None;
            }
            Outcome::Stale => {
                sh.c.req_err.fetch_add(1, Ordering::Relaxed);
                sh.event("req_err").await;
                send = None;
            }
        }
        reused = true;
        if !keepalive {
            send = None;
        }
    }
}

async fn ws_worker(a: Args, sh: Arc<Shared>) {
    while Instant::now() < sh.end {
        let s = match TcpStream::connect(a.target).await {
            Ok(s) => s,
            Err(_) => {
                sh.c.ws_connect_err.fetch_add(1, Ordering::Relaxed);
                sh.event("ws_connect_err").await;
                tokio::time::sleep(Duration::from_millis(50)).await;
                continue;
            }
        };
        let port = s.local_addr().map(|a| a.port()).unwrap_or(0);
        let url = format!("ws://{}{}", a.target, a.ws_path);
        let mut ws = match tokio_tungstenite::client_async(url, s).await {
            Ok((ws, _)) => ws,
            Err(_) => {
                sh.c.ws_connect_err.fetch_add(1, Ordering::Relaxed);
                sh.event("ws_connect_err").await;
                tokio::time::sleep(Duration::from_millis(50)).await;
                continue;
            }
        };
        sh.c.ws_opened.fetch_add(1, Ordering::Relaxed);
        if !a.ws_first_delay.is_zero() {
            tokio::time::sleep(a.ws_first_delay).await;
        }
        let mut tick = tokio::time::interval(a.ws_interval);
        let dropped = loop {
            tick.tick().await;
            if Instant::now() >= sh.end {
                let _ = ws.close(None).await;
                break false;
            }
            let t = Instant::now();
            if let Err(e) = ws.send(Message::text("ping")).await {
                sh.detail(&format!("ws send: {e}")).await;
                break true;
            }
            match tokio::time::timeout(Duration::from_secs(2), ws.next()).await {
                Ok(Some(Ok(Message::Text(_)))) => {
                    sh.c.ws_msgs.fetch_add(1, Ordering::Relaxed);
                    let _ = sh.ws_rtt.lock().await.record((t.elapsed().as_micros() as u64).max(1));
                }
                Ok(Some(Ok(_))) => {}
                Ok(Some(Err(e))) => {
                    sh.detail(&format!("ws recv (client port {port}): {e}")).await;
                    break true;
                }
                Ok(None) => {
                    sh.detail("ws recv: end of stream").await;
                    break true;
                }
                Err(_) => {
                    sh.c.ws_msg_timeouts.fetch_add(1, Ordering::Relaxed);
                    break true;
                }
            }
        };
        if dropped {
            sh.c.ws_dropped.fetch_add(1, Ordering::Relaxed);
            sh.event("ws_dropped").await;
        }
    }
}

async fn sse_worker(a: Args, sh: Arc<Shared>) {
    while Instant::now() < sh.end {
        let mut s = match TcpStream::connect(a.target).await {
            Ok(s) => s,
            Err(_) => {
                sh.c.sse_connect_err.fetch_add(1, Ordering::Relaxed);
                sh.event("sse_connect_err").await;
                tokio::time::sleep(Duration::from_millis(50)).await;
                continue;
            }
        };
        let req = format!(
            "GET {} HTTP/1.1\r\nHost: localhost\r\nAccept: text/event-stream\r\n\r\n",
            a.sse_path
        );
        if s.write_all(req.as_bytes()).await.is_err() {
            sh.c.sse_connect_err.fetch_add(1, Ordering::Relaxed);
            continue;
        }
        let mut got_header = false;
        let mut tail = String::new();
        let dropped = loop {
            let mut buf = [0u8; 8192];
            let left = sh.end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break false;
            }
            match tokio::time::timeout(left.min(Duration::from_secs(5)), s.read(&mut buf)).await {
                Ok(Ok(0)) | Ok(Err(_)) => break Instant::now() < sh.end,
                Ok(Ok(n)) => {
                    tail.push_str(&String::from_utf8_lossy(&buf[..n]));
                    if !got_header && tail.contains("\r\n\r\n") {
                        got_header = true;
                        if !tail.starts_with("HTTP/1.1 200") {
                            sh.event("sse_status").await;
                            break true;
                        }
                        sh.c.sse_opened.fetch_add(1, Ordering::Relaxed);
                    }
                    let k = tail.matches("event: token").count() as u64;
                    sh.c.sse_events.fetch_add(k, Ordering::Relaxed);
                    if let Some(p) = tail.rfind("event: token") {
                        tail.drain(..p + "event: token".len());
                    }
                }
                Err(_) => {
                    if Instant::now() >= sh.end {
                        break false;
                    }
                    break true; // 5 s with no event on a 200 ms stream
                }
            }
        };
        if dropped {
            sh.c.sse_dropped.fetch_add(1, Ordering::Relaxed);
            sh.event("sse_dropped").await;
        }
    }
}

#[tokio::main(flavor = "multi_thread", worker_threads = 4)]
async fn main() {
    let a = parse();
    let start = Instant::now();
    let sh = Arc::new(Shared {
        c: Counters::default(),
        start,
        end: start + a.duration,
        lat: Mutex::new(Histogram::new_with_bounds(1, 60_000_000, 3).unwrap_or_else(|_| unreachable!())),
        ws_rtt: Mutex::new(Histogram::new_with_bounds(1, 60_000_000, 3).unwrap_or_else(|_| unreachable!())),
        events: Mutex::new(Vec::new()),
        details: Mutex::new(Vec::new()),
    });
    let mut tasks = Vec::new();
    for i in 0..a.ws {
        let (a, sh) = (a.clone(), sh.clone());
        tasks.push(tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis((i as u64 * 3) % 500)).await;
            ws_worker(a, sh).await
        }));
    }
    for i in 0..a.sse {
        let (a, sh) = (a.clone(), sh.clone());
        tasks.push(tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis((i as u64 * 3) % 500)).await;
            sse_worker(a, sh).await
        }));
    }
    for i in 0..a.conns {
        tasks.push(tokio::spawn(http_worker(i, a.clone(), sh.clone())));
    }
    for t in tasks {
        let _ = t.await;
    }
    let el = start.elapsed().as_secs_f64();
    let g = |x: &AtomicU64| x.load(Ordering::Relaxed);
    let lat = sh.lat.lock().await;
    let rtt = sh.ws_rtt.lock().await;
    let mut ev = sh.events.lock().await.clone();
    ev.sort();
    // bucket events per 250 ms for a compact timeline
    let mut timeline: std::collections::BTreeMap<String, std::collections::BTreeMap<u64, u64>> =
        Default::default();
    for (t, k) in &ev {
        *timeline.entry(k.clone()).or_default().entry(t / 250 * 250).or_default() += 1;
    }
    let c = &sh.c;
    let out = serde_json::json!({
        "elapsed_s": el,
        "http": {
            "ok": g(&c.ok), "slow_ok": g(&c.slow_ok), "rps": g(&c.ok) as f64 / el,
            "status_err": g(&c.status_err), "connect_err": g(&c.connect_err),
            "req_err": g(&c.req_err), "stale_retried": g(&c.stale_retried),
            "stale_retry_failed": g(&c.stale_retry_failed),
            "p50_us": lat.value_at_quantile(0.5), "p90_us": lat.value_at_quantile(0.9),
            "p99_us": lat.value_at_quantile(0.99), "p999_us": lat.value_at_quantile(0.999),
            "max_us": lat.max(),
        },
        "ws": {
            "opened": g(&c.ws_opened), "connect_err": g(&c.ws_connect_err),
            "dropped": g(&c.ws_dropped), "msgs": g(&c.ws_msgs),
            "msg_timeouts": g(&c.ws_msg_timeouts),
            "rtt_p50_us": rtt.value_at_quantile(0.5), "rtt_p99_us": rtt.value_at_quantile(0.99),
        },
        "sse": {
            "opened": g(&c.sse_opened), "connect_err": g(&c.sse_connect_err),
            "dropped": g(&c.sse_dropped), "events": g(&c.sse_events),
        },
        "timeline_ms": timeline,
        "error_details": *sh.details.lock().await,
    });
    println!("{out}");
}
