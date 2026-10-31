//! Upstream timeouts and large streamed bodies.

mod common;

use std::time::{Duration, Instant};

use common::*;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn upstream_timeouts_are_enforced() {
    let h = Harness::start(Opts::default()).await;
    // read timeout 500 ms on /api/slow; upstream sleeps 3 s
    let t = Instant::now();
    let r = get(h.edge, "/api/slow?ms=3000", &[]).await.unwrap();
    let took = t.elapsed();
    assert_eq!(r.status, 504, "{}", String::from_utf8_lossy(&r.body));
    assert_eq!(r.json()["errors"][0]["code"], "upstream_timeout");
    assert!(took >= Duration::from_millis(450) && took < Duration::from_millis(1500), "{took:?}");
    // under the limit passes
    let r = get(h.edge, "/api/slow?ms=100", &[]).await.unwrap();
    assert_eq!(r.status, 200);

    // connect timeout (300 ms) to a black-holed TEST-NET address, or a fast 502 if the host
    // has no route; either way bounded
    let t = Instant::now();
    let r = get(h.edge, "/api/blackhole/x", &[]).await.unwrap();
    let took = t.elapsed();
    eprintln!("blackhole: {} in {took:?}", r.status);
    assert!(r.status == 504 || r.status == 502);
    assert!(took < Duration::from_millis(1500), "{took:?}");

    // upstream gone (closed port) -> 502 quickly
    let dead = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
    let mut routes: serde_json::Value = serde_json::from_str(&routes_json(5, h.up, h.raw, h.up)).unwrap();
    routes["routes"].as_array_mut().unwrap().push(serde_json::json!(
        {"id": "dead", "prefix": "/api/dead/", "upstream": dead.to_string(), "auth": "public"}));
    std::fs::write(&h.routes_path, routes.to_string()).unwrap();
    tokio::time::sleep(Duration::from_millis(400)).await;
    let r = get(h.edge, "/api/dead/x", &[]).await.unwrap();
    assert_eq!(r.status, 502);
    assert_eq!(r.json()["errors"][0]["code"], "upstream_unavailable");
}

const MIB: u64 = 1 << 20;

async fn upload(h: &Harness, len: u64, chunked: bool) -> serde_json::Value {
    let mut s = TcpStream::connect(h.edge).await.unwrap();
    let head = if chunked {
        "POST /acme/api/upload HTTP/1.1\r\nHost: x\r\nConnection: close\r\nTransfer-Encoding: chunked\r\n\r\n".to_string()
    } else {
        format!("POST /acme/api/upload HTTP/1.1\r\nHost: x\r\nConnection: close\r\nContent-Length: {len}\r\n\r\n")
    };
    s.write_all(head.as_bytes()).await.unwrap();
    let mut off = 0u64;
    while off < len {
        let n = (256 * 1024).min(len - off);
        let v: Vec<u8> = (off..off + n).map(upstreams::pattern_byte).collect();
        if chunked {
            s.write_all(format!("{n:x}\r\n").as_bytes()).await.unwrap();
            s.write_all(&v).await.unwrap();
            s.write_all(b"\r\n").await.unwrap();
        } else {
            s.write_all(&v).await.unwrap();
        }
        off += n;
    }
    if chunked {
        s.write_all(b"0\r\n\r\n").await.unwrap();
    }
    let mut buf = Vec::new();
    s.read_to_end(&mut buf).await.unwrap();
    parse_response(&buf).unwrap().json()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn large_bodies_stream_both_ways() {
    let h = Harness::start(Opts::default()).await;
    let len = 96 * MIB;
    let want = upstreams::fnv_of_pattern(len);
    let hwm0 = vm_kib(h.pid(), "VmHWM:");

    let t = Instant::now();
    let j = upload(&h, len, false).await;
    assert_eq!(j["bytes"], len);
    assert_eq!(j["fnv"], want);
    let j = upload(&h, len, true).await;
    assert_eq!(j["bytes"], len);
    assert_eq!(j["fnv"], want);
    eprintln!("2 x {} MiB upload in {:?}", len / MIB, t.elapsed());

    // download: read incrementally, verify every byte
    let t = Instant::now();
    let mut s = TcpStream::connect(h.edge).await.unwrap();
    s.write_all(&build_get(&format!("/acme/api/download?bytes={len}"), &[])).await.unwrap();
    let mut head = Vec::new();
    let mut body_bytes = 0u64;
    let mut sum: u64 = 0xcbf29ce484222325;
    let mut in_body = false;
    let mut chunked = false;
    let mut raw_body = Vec::new();
    loop {
        let mut tmp = vec![0u8; 256 * 1024];
        let n = s.read(&mut tmp).await.unwrap();
        if n == 0 {
            break;
        }
        if !in_body {
            head.extend_from_slice(&tmp[..n]);
            if let Some(p) = head.windows(4).position(|w| w == b"\r\n\r\n") {
                let h = String::from_utf8_lossy(&head[..p]).to_lowercase();
                chunked = h.contains("transfer-encoding: chunked");
                raw_body.extend_from_slice(&head[p + 4..]);
                in_body = true;
            }
        } else {
            raw_body.extend_from_slice(&tmp[..n]);
        }
        if in_body && !chunked {
            for b in raw_body.drain(..) {
                sum = (sum ^ u64::from(b)).wrapping_mul(0x100000001b3);
                body_bytes += 1;
            }
        }
    }
    if chunked {
        let r = parse_response(&[b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n".as_slice(), &raw_body].concat()).unwrap();
        for b in r.body {
            sum = (sum ^ u64::from(b)).wrapping_mul(0x100000001b3);
            body_bytes += 1;
        }
    }
    assert_eq!(body_bytes, len);
    assert_eq!(format!("{sum:016x}"), want);
    eprintln!("{} MiB download in {:?}", len / MIB, t.elapsed());

    let hwm1 = vm_kib(h.pid(), "VmHWM:");
    eprintln!("edge VmHWM {hwm0} KiB -> {hwm1} KiB");
    // 3 x 96 MiB went through; peak RSS must not grow by anything close to a body
    assert!(hwm1 - hwm0 < 32 * 1024, "edge buffered a body: {hwm0} -> {hwm1} KiB");
}
