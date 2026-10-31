//! PROXY protocol v1/v2 from trusted (127.0.0.1) and untrusted (127.0.0.2) sources.

mod common;

use std::net::SocketAddr;
use std::time::{Duration, Instant};

use common::*;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

fn v2(src: &str, dst: &str) -> Vec<u8> {
    let src: SocketAddr = src.parse().unwrap();
    let dst: SocketAddr = dst.parse().unwrap();
    ppp::v2::Builder::with_addresses(
        ppp::v2::Version::Two | ppp::v2::Command::Proxy,
        ppp::v2::Protocol::Stream,
        (src, dst),
    )
    .build()
    .unwrap()
}

/// true when the edge closed the connection without an HTTP response.
async fn closed_without_response(mut s: tokio::net::TcpStream, bytes: &[u8]) -> bool {
    let _ = s.write_all(bytes).await;
    let mut buf = Vec::new();
    match tokio::time::timeout(Duration::from_secs(5), s.read_to_end(&mut buf)).await {
        Ok(Ok(_)) => buf.is_empty(),
        Ok(Err(_)) => true, // reset
        Err(_) => false,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn proxy_protocol_trust_rules() {
    let h = Harness::start(Opts {
        proxy_protocol: true,
        trusted: vec!["127.0.0.1/32"],
        ..Opts::default()
    })
    .await;
    let req = build_get("/acme/api/public/pp", &[("X-Forwarded-For", "6.6.6.6")]);

    // trusted v1: client IP = PROXY source; client XFF is not believed (source untrusted)
    let mut b = b"PROXY TCP4 203.0.113.7 10.0.0.1 51000 443\r\n".to_vec();
    b.extend_from_slice(&req);
    let r = send_raw_on(connect_from([127, 0, 0, 1], h.edge).await, &b).await.unwrap();
    assert_eq!(r.status, 200);
    assert_eq!(r.json()["headers"]["x-kelta-client-ip"], serde_json::json!(["203.0.113.7"]));

    // trusted v2 IPv6, then keep-alive: 3 requests on the same connection keep the address
    let mut s = connect_from([127, 0, 0, 1], h.edge).await;
    s.write_all(&v2("[2001:db8::7]:4000", "[2001:db8::1]:443")).await.unwrap();
    for i in 0..3 {
        let one = format!("GET /api/public/ka{i} HTTP/1.1\r\nHost: localhost\r\n\r\n");
        s.write_all(one.as_bytes()).await.unwrap();
        let mut buf = Vec::new();
        loop {
            let mut tmp = [0u8; 4096];
            let n = s.read(&mut tmp).await.unwrap();
            assert!(n > 0, "closed on keep-alive request {i}");
            buf.extend_from_slice(&tmp[..n]);
            if let Some(r) = parse_response(&buf) {
                let cl: usize = r.header("content-length").unwrap().parse().unwrap();
                if r.body.len() >= cl {
                    assert_eq!(r.json()["headers"]["x-kelta-client-ip"], serde_json::json!(["2001:db8::7"]));
                    break;
                }
            }
        }
    }

    // trusted PROXY source that is itself trusted -> XFF walk applies
    let mut b = b"PROXY TCP4 127.0.0.1 10.0.0.1 51000 443\r\n".to_vec();
    b.extend_from_slice(&build_get("/api/public/x", &[("X-Forwarded-For", "6.6.6.6, 198.51.100.4")]));
    let r = send_raw_on(connect_from([127, 0, 0, 1], h.edge).await, &b).await.unwrap();
    assert_eq!(r.json()["headers"]["x-kelta-client-ip"], serde_json::json!(["198.51.100.4"]));

    // v2 LOCAL (health check from the proxy) -> socket peer
    let local = ppp::v2::Builder::with_addresses(
        ppp::v2::Version::Two | ppp::v2::Command::Local,
        ppp::v2::Protocol::Unspecified,
        ppp::v2::Addresses::Unspecified,
    )
    .build()
    .unwrap();
    // (a LOCAL connection's peer is the trusted proxy itself, so its XFF would be walked;
    // send none here)
    let mut b = local.clone();
    b.extend_from_slice(&build_get("/api/public/local", &[]));
    let r = send_raw_on(connect_from([127, 0, 0, 1], h.edge).await, &b).await.unwrap();
    assert_eq!(r.json()["headers"]["x-kelta-client-ip"], serde_json::json!(["127.0.0.1"]));

    // trusted without a header -> refused (header is mandatory from a trusted peer)
    assert!(closed_without_response(connect_from([127, 0, 0, 1], h.edge).await, &req).await);
    // trusted, malformed header -> refused
    assert!(
        closed_without_response(connect_from([127, 0, 0, 1], h.edge).await, b"PROXY TCP4 x y 1 2\r\nGET / HTTP/1.1\r\n\r\n")
            .await
    );
    // trusted, silent -> closed after proxy_header_timeout (1 s)
    let t = Instant::now();
    assert!(closed_without_response(connect_from([127, 0, 0, 1], h.edge).await, b"").await);
    let waited = t.elapsed();
    assert!(waited >= Duration::from_millis(900) && waited < Duration::from_secs(3), "{waited:?}");

    // untrusted source sending a PROXY header -> refused, never reaches the upstream
    let mut b = b"PROXY TCP4 203.0.113.99 10.0.0.1 1 443\r\n".to_vec();
    b.extend_from_slice(&req);
    assert!(closed_without_response(connect_from([127, 0, 0, 2], h.edge).await, &b).await);
    let mut b = v2("203.0.113.99:1", "10.0.0.1:443");
    b.extend_from_slice(&req);
    assert!(closed_without_response(connect_from([127, 0, 0, 2], h.edge).await, &b).await);

    // untrusted direct connection -> served, client IP = socket peer, XFF ignored
    let r = send_raw_on(connect_from([127, 0, 0, 2], h.edge).await, &req).await.unwrap();
    assert_eq!(r.status, 200);
    assert_eq!(r.json()["headers"]["x-kelta-client-ip"], serde_json::json!(["127.0.0.2"]));

    // h2c after a PROXY v2 header works too
    let mut s = connect_from([127, 0, 0, 1], h.edge).await;
    s.write_all(&v2("192.0.2.55:1234", "10.0.0.1:443")).await.unwrap();
    let (mut send, conn) = hyper::client::conn::http2::handshake(
        hyper_util::rt::TokioExecutor::new(),
        hyper_util::rt::TokioIo::new(s),
    )
    .await
    .unwrap();
    tokio::spawn(conn);
    let resp = send
        .send_request(
            http::Request::get("http://127.0.0.1/api/public/h2pp")
                .body(http_body_util::Empty::<bytes::Bytes>::new())
                .unwrap(),
        )
        .await
        .unwrap();
    use http_body_util::BodyExt;
    let body = resp.into_body().collect().await.unwrap().to_bytes();
    let j: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(j["headers"]["x-kelta-client-ip"], serde_json::json!(["192.0.2.55"]));

    let m = h.metrics().await;
    eprintln!("pp stats: {m}");
    assert!(m["pp_rejected"].as_u64().unwrap() >= 5);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn untrusted_refuse_policy() {
    let h = Harness::start(Opts {
        proxy_protocol: true,
        trusted: vec!["127.0.0.1/32"],
        untrusted_policy: "refuse",
        ..Opts::default()
    })
    .await;
    let req = build_get("/api/public/x", &[]);
    assert!(closed_without_response(connect_from([127, 0, 0, 2], h.edge).await, &req).await);
}
