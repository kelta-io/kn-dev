//! WebSocket pass-through, SSE without buffering, HTTP/2 (h2c) downstream and upstream.

mod common;

use std::time::{Duration, Instant};

use bytes::Bytes;
use common::*;
use futures_util::{SinkExt, StreamExt};
use http_body_util::{BodyExt, Empty};
use hyper_util::rt::{TokioExecutor, TokioIo};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message;

async fn ws(addr: std::net::SocketAddr, path: &str) -> tokio_tungstenite::WebSocketStream<TcpStream> {
    let s = TcpStream::connect(addr).await.unwrap();
    let (ws, resp) = tokio_tungstenite::client_async(format!("ws://{addr}{path}"), s)
        .await
        .expect("ws handshake");
    assert_eq!(resp.status().as_u16(), 101);
    ws
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn websocket_bidirectional_through_proxy() {
    let h = Harness::start(Opts::default()).await;

    // echo: text + 1 MiB binary, both directions, via slug path
    let mut c = ws(h.edge, "/acme/ws/echo").await;
    for i in 0..200 {
        c.send(Message::text(format!("msg-{i}"))).await.unwrap();
        let m = c.next().await.unwrap().unwrap();
        assert_eq!(m, Message::text(format!("msg-{i}")));
    }
    let big: Vec<u8> = (0..(1 << 20)).map(|i| (i % 251) as u8).collect();
    c.send(Message::binary(big.clone())).await.unwrap();
    let m = c.next().await.unwrap().unwrap();
    assert_eq!(m.into_data().as_ref(), big.as_slice());
    c.close(None).await.unwrap();
    // close handshake propagates: next read ends
    let end = tokio::time::timeout(Duration::from_secs(3), async {
        while let Some(m) = c.next().await {
            if m.is_err() || matches!(m, Ok(Message::Close(_))) {
                break;
            }
        }
    })
    .await;
    assert!(end.is_ok(), "close did not propagate");

    // broadcast: server-push to other clients through the proxy
    let mut a = ws(h.edge, "/ws/broadcast").await;
    let mut b = ws(h.edge, "/ws/broadcast").await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    a.send(Message::text("hello-from-a")).await.unwrap();
    for c in [&mut a, &mut b] {
        let m = tokio::time::timeout(Duration::from_secs(2), c.next()).await.unwrap().unwrap().unwrap();
        assert_eq!(m, Message::text("hello-from-a"));
    }

    // RTT through the edge vs direct (100 round trips)
    let rtt = |name: &'static str, mut c: tokio_tungstenite::WebSocketStream<TcpStream>| async move {
        let mut v = Vec::new();
        for i in 0..100 {
            let t = Instant::now();
            c.send(Message::text(format!("{i}"))).await.unwrap();
            c.next().await.unwrap().unwrap();
            v.push(t.elapsed().as_micros() as u64);
        }
        v.sort();
        eprintln!("ws rtt {name}: p50 {} us, p99 {} us", v[50], v[98]);
        v[50]
    };
    let direct = rtt("direct", ws(h.up, "/ws/echo").await).await;
    let edge = rtt("edge", ws(h.edge, "/ws/echo").await).await;
    assert!(edge < direct + 2_000, "edge adds > 2 ms per ws round trip");
    assert!(h.metrics().await["http"]["ws_upgrades"].as_u64().unwrap() >= 4);
}

/// Reads an SSE response over raw HTTP/1 and records, per event, arrival time minus the
/// upstream's `t_ns` stamp (same host clock). Returns (ttfb of first event, per-event µs).
async fn sse_latencies(addr: std::net::SocketAddr, target: &str) -> (Duration, Vec<u64>) {
    let mut s = TcpStream::connect(addr).await.unwrap();
    let req = build_get(target, &[("Accept", "text/event-stream")]);
    let t0 = Instant::now();
    s.write_all(&req).await.unwrap();
    let mut buf = Vec::new();
    let mut seen = 0usize;
    let mut lat = Vec::new();
    let mut ttfb = None;
    loop {
        let mut tmp = [0u8; 8192];
        let n = s.read(&mut tmp).await.unwrap();
        if n == 0 {
            break;
        }
        let arrival = upstreams::now_ns();
        buf.extend_from_slice(&tmp[..n]);
        let text = String::from_utf8_lossy(&buf).into_owned();
        let stamps: Vec<u128> = text
            .match_indices("\"t_ns\":")
            .map(|(i, _)| {
                text[i + 7..].chars().take_while(|c| c.is_ascii_digit()).collect::<String>().parse().unwrap()
            })
            .collect();
        for t in &stamps[seen..] {
            if ttfb.is_none() {
                ttfb = Some(t0.elapsed());
            }
            lat.push(((arrival.saturating_sub(*t)) / 1000) as u64);
        }
        seen = stamps.len();
    }
    (ttfb.expect("no events"), lat)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sse_streams_without_buffering() {
    let h = Harness::start(Opts::default()).await;
    // 40 tiny events, 50 ms apart: a buffering proxy would deliver them in batches
    let target = "/api/sse?n=40&interval_ms=50&first_ms=0";
    let (ttfb_d, mut d) = sse_latencies(h.up, target).await;
    let (ttfb_e, mut e) = sse_latencies(h.edge, &format!("/acme{target}")).await;
    assert_eq!(e.len(), 40);
    d.sort();
    e.sort();
    eprintln!(
        "sse direct: ttfb {:?}, per-event p50 {} us max {} us",
        ttfb_d, d[20], d[39]
    );
    eprintln!(
        "sse edge:   ttfb {:?}, per-event p50 {} us max {} us",
        ttfb_e, e[20], e[39]
    );
    assert!(ttfb_e < Duration::from_millis(100));
    assert!(e[39] < 20_000, "an event was held > 20 ms by the edge");
    assert!(e[20] < d[20] + 2_000);

    // authenticated AI-chat style stream (required route, kind sse)
    let tok = h.hs_token(claims(Some(ACME)));
    let r = get(h.edge, "/acme/api/ai/chat/stream?n=3&interval_ms=10", &[("Authorization", &format!("Bearer {tok}"))]).await.unwrap();
    assert_eq!(r.status, 200);
    assert_eq!(r.header("content-type"), Some("text/event-stream"));
    assert_eq!(String::from_utf8_lossy(&r.body).matches("event: token").count(), 3);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn http2_downstream_and_upstream() {
    let h = Harness::start(Opts::default()).await;
    let s = TcpStream::connect(h.edge).await.unwrap();
    let (mut send, conn) = hyper::client::conn::http2::handshake(TokioExecutor::new(), TokioIo::new(s))
        .await
        .expect("h2c handshake");
    tokio::spawn(conn);

    // 50 concurrent streams on one h2 connection; h1 upstream and h2c upstream routes
    let mut tasks = Vec::new();
    for i in 0..50 {
        let mut send = send.clone();
        let path = if i % 2 == 0 { "/acme/api/public/h2" } else { "/acme/api/h2/up" };
        tasks.push(tokio::spawn(async move {
            let req = http::Request::get(format!("http://127.0.0.1{path}?i={i}"))
                .body(Empty::<Bytes>::new())
                .unwrap();
            let resp = send.send_request(req).await.unwrap();
            assert_eq!(resp.version(), http::Version::HTTP_2);
            let st = resp.status().as_u16();
            let body = resp.into_body().collect().await.unwrap().to_bytes();
            let j = serde_json::from_slice::<serde_json::Value>(&body)
                .unwrap_or_else(|_| serde_json::json!({"raw": String::from_utf8_lossy(&body)}));
            (i, st, j)
        }));
    }
    for t in tasks {
        let (i, st, j) = t.await.unwrap();
        assert_eq!(st, 200, "stream {i}: {j}\n{}", h.log());
        let want = if i % 2 == 0 { "HTTP/1.1" } else { "HTTP/2.0" };
        assert_eq!(j["version"], want, "upstream protocol for stream {i}");
        assert_eq!(j["headers"]["x-tenant-slug"], serde_json::json!(["acme"]));
    }

    // SSE over an h2 downstream stream, first event fast
    let t0 = Instant::now();
    let req = http::Request::get("http://127.0.0.1/api/sse?n=5&interval_ms=50")
        .body(Empty::<Bytes>::new())
        .unwrap();
    let resp = send.send_request(req).await.unwrap();
    let mut body = resp.into_body();
    let first = body.frame().await.unwrap().unwrap();
    assert!(first.data_ref().unwrap().starts_with(b"id: 0"));
    assert!(t0.elapsed() < Duration::from_millis(100));
    let mut n = 1;
    while let Some(f) = body.frame().await {
        if let Ok(d) = f.unwrap().into_data() {
            n += String::from_utf8_lossy(&d).matches("event: token").count();
        }
    }
    assert_eq!(n, 5);
    send.ready().await.unwrap();
}
