//! The adapter end to end: raw sockets in, a raw upstream recorder behind (spec p1/10 test map:
//! C5, C28, R17, M3, M5 and the forwarding rules).

#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

mod common;

use std::net::SocketAddr;
use std::time::{Duration, Instant};

use common::{Action, Client, PATIENCE, Running, Upstream, ok, public_route, read_response, request, test_routes};
use kn_edge_core::testing::EdgeBuilder;
use serde_json::json;
use tokio::io::AsyncWriteExt;

/// A smuggled request appended to each corpus case.
const SMUGGLED: &str = "GET /acme/api/public/smuggled HTTP/1.1\r\nHost: app.example.test\r\n\r\n";

fn case(head: &str, body: &str) -> Vec<u8> {
    format!("{head}\r\n{body}{SMUGGLED}").into_bytes()
}

/// C28: every framing ambiguity reaches the upstream as at most one request, and never as the
/// smuggled one. Required before any Pingora bump merges (docs/pingora.md).
#[tokio::test]
async fn smuggling_corpus() {
    let upstream = Upstream::ok().await;
    let edge = Running::start(upstream.addr, &[]).await;
    let post = "POST /acme/api/public/a HTTP/1.1\r\nHost: app.example.test\r\n";
    let corpus: Vec<(&str, Vec<u8>)> = vec![
        (
            "CL.TE",
            case(
                &format!("{post}Content-Length: 6\r\nTransfer-Encoding: chunked\r\n"),
                "0\r\n\r\nX",
            ),
        ),
        (
            "TE.CL",
            case(
                &format!("{post}Transfer-Encoding: chunked\r\nContent-Length: 3\r\n"),
                "8\r\nSMUGGLED\r\n0\r\n\r\n",
            ),
        ),
        (
            "TE.TE second value",
            case(
                &format!("{post}Transfer-Encoding: chunked\r\nTransfer-Encoding: x\r\n"),
                "0\r\n\r\n",
            ),
        ),
        (
            "TE.TE identity",
            case(&format!("{post}Transfer-Encoding: chunked, identity\r\n"), "0\r\n\r\n"),
        ),
        (
            "TE.TE xchunked",
            case(
                &format!("{post}Transfer-Encoding: xchunked\r\nContent-Length: 5\r\n"),
                "0\r\n\r\n",
            ),
        ),
        (
            "TE.TE space before colon",
            case(&format!("{post}Transfer-Encoding : chunked\r\n"), "0\r\n\r\n"),
        ),
        (
            "TE.TE obs-fold",
            case(
                &format!("{post}Transfer-Encoding: identity\r\n chunked\r\n"),
                "0\r\n\r\n",
            ),
        ),
        (
            "duplicate Content-Length",
            case(&format!("{post}Content-Length: 5\r\nContent-Length: 6\r\n"), "hello!"),
        ),
        (
            "listed Content-Length",
            case(&format!("{post}Content-Length: 5, 6\r\n"), "hello!"),
        ),
        (
            "HTTP/1.0 with Transfer-Encoding",
            case(
                "POST /acme/api/public/a HTTP/1.0\r\nHost: app.example.test\r\nTransfer-Encoding: chunked\r\n",
                "0\r\n\r\n",
            ),
        ),
        (
            "bare LF",
            format!("POST /acme/api/public/a HTTP/1.1\nHost: app.example.test\nContent-Length: 0\n\n{SMUGGLED}")
                .into_bytes(),
        ),
    ];
    for (name, bytes) in corpus {
        let before = upstream.seen().len();
        let mut client = edge.connect().await;
        let _ = client.try_write(&bytes).await;
        let mut statuses = Vec::new();
        while let Some(response) = client.response_within(Duration::from_secs(5), false).await {
            // Refused by the edge's framing check or by the fork's (Pingora's early refusal):
            // the same envelope either way.
            assert_early_error(&response, 400, "BAD_REQUEST", name);
            statuses.push(response.status);
        }
        // Whatever reached the upstream has arrived by now.
        tokio::time::sleep(Duration::from_millis(100)).await;
        let seen = upstream.seen();
        let reached = &seen[before..];
        assert!(
            reached.len() <= 1,
            "{name}: {} requests reached the upstream",
            reached.len()
        );
        assert!(
            reached
                .iter()
                .all(|s| !String::from_utf8_lossy(&s.target()).contains("smuggled")),
            "{name}: the smuggled request reached the upstream"
        );
        assert!(
            statuses.iter().all(|s| *s == 400),
            "{name}: answered {statuses:?}, not 400"
        );
    }
}

/// R17, M3 (finding 4): a head that is not complete within the header-read timeout is closed
/// without an answer, however steadily its bytes trickle in.
#[tokio::test]
async fn slow_header_is_closed_at_the_deadline() {
    let upstream = Upstream::ok().await;
    let edge = Running::start(
        upstream.addr,
        &[("edge.downstream.header-read-timeout-ms", json!(1000))],
    )
    .await;
    let mut client = edge.connect().await;
    let started = Instant::now();
    client.write(b"GET /acme/api/public/x HTTP/1.1\r\n").await;
    let writer = tokio::spawn(async move {
        for _ in 0..40 {
            tokio::time::sleep(Duration::from_millis(200)).await;
            if !client.try_write(b"X-Slow: 1\r\n").await {
                return client;
            }
        }
        client
    });
    let mut client = writer.await.unwrap();
    assert!(client.closed_within(PATIENCE).await, "the connection stayed open");
    let waited = started.elapsed();
    assert!(
        waited >= Duration::from_millis(900) && waited < Duration::from_secs(6),
        "closed after {waited:?}"
    );
    assert!(upstream.seen().is_empty());
}

/// M5: a client that goes away mid-response or mid-body is counted, not logged at ERROR.
#[tokio::test]
async fn client_disconnect_logs_no_error() {
    let logs = common::capture_logs();
    let chunk = |text: &str| format!("{:x}\r\n{text}\r\n", text.len()).into_bytes();
    let mut parts = vec![(
        Duration::ZERO,
        b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nTransfer-Encoding: chunked\r\n\r\n".to_vec(),
    )];
    for _ in 0..30 {
        parts.push((Duration::from_millis(50), chunk(&"x".repeat(4096))));
    }
    let upstream = Upstream::start(move |seen| {
        if seen.method() == "POST" {
            Action::Respond(ok("ok"))
        } else {
            Action::Stream(parts.clone())
        }
    })
    .await;
    let edge = Running::start(upstream.addr, &[]).await;

    // Mid-response: read the head, then go away.
    let mut client = edge.connect().await;
    client.write(&request("GET", "/acme/api/public/stream", &[], b"")).await;
    let head = tokio::time::timeout(PATIENCE, client.reader.until(b"\r\n\r\n"))
        .await
        .unwrap()
        .unwrap();
    assert!(head.is_some());
    drop(client);

    // Mid-body: half a body, then go away.
    let mut client = edge.connect().await;
    client
        .write(&request(
            "POST",
            "/acme/api/public/upload",
            &[("Content-Length", "1000")],
            b"0123456789",
        ))
        .await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    drop(client);

    tokio::time::sleep(Duration::from_secs(2)).await;
    let text = logs.text();
    let errors: Vec<&str> = text.lines().filter(|l| l.contains("ERROR")).collect();
    assert!(errors.is_empty(), "ERROR lines: {errors:#?}");
}

/// `Authorization` and `Cookie` reach only a route with `forwardCredentials`.
#[tokio::test]
async fn authorization_and_cookie_removed_unless_forward_credentials() {
    let upstream = Upstream::ok().await;
    let edge = Running::start(upstream.addr, &[]).await;
    let bearer = format!("Bearer {}", edge.token());
    let response = edge
        .get("/acme/api/users", &[("Authorization", &bearer), ("Cookie", "a=b")])
        .await;
    assert_eq!(response.status, 200, "{}", response.text());
    let response = edge
        .get(
            "/acme/oauth2/authorize",
            &[
                ("Host", "auth.example.test"),
                ("Authorization", "Basic c3BhOnNlY3JldA=="),
                ("Cookie", "a=b"),
            ],
        )
        .await;
    assert_eq!(response.status, 200, "{}", response.text());
    let seen = upstream.wait_for(2).await;
    let api = &seen[0];
    assert!(!api.has_header("authorization"));
    assert!(!api.has_header("cookie"));
    assert!(api.has_header("kn-assertion"));
    let identity = &seen[1];
    assert_eq!(
        identity.header("authorization").as_deref(),
        Some("Basic c3BhOnNlY3JldA==")
    );
    assert_eq!(identity.header("cookie").as_deref(), Some("a=b"));
}

/// C28 (finding 2): an `Upgrade` on an `http` route is stripped, never tunnelled.
#[tokio::test]
async fn upgrade_on_http_route_is_not_forwarded() {
    let upstream = Upstream::ok().await;
    let edge = Running::start(upstream.addr, &[]).await;
    let response = edge
        .get(
            "/acme/api/public/socket",
            &[
                ("Connection", "Upgrade"),
                ("Upgrade", "websocket"),
                ("Sec-WebSocket-Version", "13"),
                ("Sec-WebSocket-Key", "dGhlIHNhbXBsZSBub25jZQ=="),
            ],
        )
        .await;
    assert_ne!(response.status, 101);
    for seen in upstream.seen() {
        assert!(!seen.has_header("upgrade"), "{:?}", seen.request_line());
        assert!(
            !seen
                .header("connection")
                .is_some_and(|v| v.to_ascii_lowercase().contains("upgrade"))
        );
    }
}

/// C28 (finding 2): an upstream `101` on a route that denies upgrades is `502`.
#[tokio::test]
async fn upstream_101_on_http_route_is_502() {
    let upstream = Upstream::start(|_| {
        Action::Respond(
            b"HTTP/1.1 101 Switching Protocols\r\nConnection: Upgrade\r\nUpgrade: websocket\r\n\r\n".to_vec(),
        )
    })
    .await;
    let edge = Running::start(upstream.addr, &[]).await;
    let response = edge
        .get(
            "/acme/api/public/socket",
            &[("Connection", "Upgrade"), ("Upgrade", "websocket")],
        )
        .await;
    assert_eq!(response.status, 502);
    assert_eq!(response.json()["errors"][0]["code"], "UPSTREAM_UNAVAILABLE");
}

/// An edge-CORS route's preflight is answered by the edge.
#[tokio::test]
async fn preflight_is_not_forwarded() {
    let upstream = Upstream::ok().await;
    let edge = Running::start(upstream.addr, &[]).await;
    let response = edge
        .send(&request(
            "OPTIONS",
            "/acme/api/users",
            &[
                ("Origin", "https://spa.example.test"),
                ("Access-Control-Request-Method", "GET"),
            ],
            b"",
        ))
        .await;
    assert!(response.status < 500, "{}", response.status);
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(upstream.seen().is_empty(), "the preflight reached the upstream");
}

/// The tenant slug stays in the path core receives.
#[tokio::test]
async fn slug_stays_in_the_forwarded_path() {
    let upstream = Upstream::ok().await;
    let edge = Running::start(upstream.addr, &[]).await;
    let response = edge.get("/acme/api/public/things?page=2", &[]).await;
    assert_eq!(response.status, 200);
    let seen = upstream.wait_for(1).await;
    assert_eq!(seen[0].target(), b"/acme/api/public/things?page=2");
}

/// `issuer` routes lose the issuer base's path; the slug stays.
#[tokio::test]
async fn issuer_path_is_removed_for_identity() {
    let upstream = Upstream::ok().await;
    let builder = EdgeBuilder::new().issuer("https://auth.example.test/auth");
    let edge = Running::start_with(builder, upstream.addr, test_routes(), &[], Duration::ZERO).await;
    let response = edge
        .get(
            "/auth/acme/.well-known/openid-configuration",
            &[("Host", "auth.example.test")],
        )
        .await;
    assert_eq!(response.status, 200, "{}", response.text());
    let seen = upstream.wait_for(1).await;
    assert_eq!(seen[0].target(), b"/acme/.well-known/openid-configuration");
}

fn assert_edge_answer(response: &common::Response, what: &str) {
    assert!(
        !response
            .headers_named("server")
            .iter()
            .any(|v| v.eq_ignore_ascii_case("pingora")),
        "{what}: Server: Pingora"
    );
    assert!(
        !response.header("date").is_some_and(|d| d.contains("06 Nov 1994")),
        "{what}: Pingora's placeholder Date"
    );
}

/// An edge error before a route matched: the envelope with `code`, `meta.requestId` =
/// `X-Request-Id`, the `api` profile, and no `Server` header at all.
fn assert_edge_error(response: &common::Response, status: u16, code: &str, what: &str) {
    assert_eq!(response.status, status, "{what}: {}", response.text());
    assert_edge_answer(response, what);
    assert!(response.header("server").is_none(), "{what}: a Server header");
    let body = response.json();
    let error = &body["errors"][0];
    assert_eq!(error["code"], code, "{what}: {}", response.text());
    assert_eq!(error["status"], status.to_string(), "{what}");
    assert!(error["meta"]["path"].is_string(), "{what}: no meta.path");
    assert_eq!(
        Some(error["meta"]["requestId"].as_str().unwrap_or_default()),
        response.header("x-request-id"),
        "{what}: meta.requestId is not X-Request-Id"
    );
    assert!(
        response
            .header("content-type")
            .is_some_and(|v| v == "application/json" || v == "application/vnd.api+json"),
        "{what}: {:?}",
        response.header("content-type")
    );
    for (name, value) in [
        ("x-content-type-options", "nosniff"),
        ("x-frame-options", "DENY"),
        ("cache-control", "no-store"),
        ("content-security-policy", "default-src 'none'; frame-ancestors 'none'"),
    ] {
        assert_eq!(response.header(name), Some(value), "{what}: {name}");
    }
}

/// An edge error for a request Pingora refused before any filter (fork patch (e)), or a framing
/// refusal of the pipeline: [`assert_edge_error`], and `Connection: close`.
fn assert_early_error(response: &common::Response, status: u16, code: &str, what: &str) {
    assert_edge_error(response, status, code, what);
    assert!(response.closes(), "{what}: no Connection: close");
}

/// C5 (finding 15): every answer a filter can reach is the edge's: the envelope, `X-Request-Id`,
/// never `Server: Pingora` or its placeholder `Date`.
#[tokio::test]
async fn no_response_carries_server_pingora() {
    let upstream = Upstream::start(|seen| {
        if seen.method() == "DELETE" {
            Action::Close
        } else {
            Action::Respond(ok("ok"))
        }
    })
    .await;
    let edge = Running::start(upstream.addr, &[]).await;
    let cases: Vec<(&str, Vec<u8>, u16)> = vec![
        ("forwarded", request("GET", "/acme/api/public/x", &[], b""), 200),
        ("unknown route", request("GET", "/nobody/api/x", &[], b""), 404),
        ("no credential", request("GET", "/acme/api/users", &[], b""), 401),
        ("trace", request("TRACE", "/acme/api/public/x", &[], b""), 405),
        ("upstream reset", request("DELETE", "/acme/api/public/x", &[], b""), 502),
        (
            "body too large",
            request("POST", "/acme/api/small/x", &[], &[b'x'; 2048]),
            413,
        ),
        ("robots", request("GET", "/robots.txt", &[], b""), 200),
    ];
    for (what, bytes, status) in cases {
        let response = edge.send(&bytes).await;
        assert_eq!(response.status, status, "{what}: {}", response.text());
        assert_edge_answer(&response, what);
        if status >= 400 {
            assert!(response.header("x-request-id").is_some(), "{what}: no X-Request-Id");
            assert!(response.json()["errors"].is_array(), "{what}: not the envelope");
        }
    }
}

/// C5 (2026-11-01 acceptance run): Pingora refuses `CONNECT` before any filter; fork patch (e)
/// hands it to the edge, which answers `405 METHOD_NOT_ALLOWED` with its envelope, then closes.
#[tokio::test]
async fn connect_is_405_with_the_envelope_and_closes() {
    let upstream = Upstream::ok().await;
    let edge = Running::start(upstream.addr, &[]).await;
    let mut client = edge.connect().await;
    client
        .write(b"CONNECT app.example.test:443 HTTP/1.1\r\nHost: app.example.test:443\r\n\r\n")
        .await;
    let response = client.response().await.expect("an answer");
    assert_early_error(&response, 405, "METHOD_NOT_ALLOWED", "CONNECT");
    assert_eq!(response.json()["errors"][0]["detail"], "Method CONNECT is not allowed");
    assert!(response.header("allow").is_none());
    assert!(client.closed_within(PATIENCE).await);
    assert!(upstream.seen().is_empty());
}

/// C5 (2026-11-01 acceptance run): every head Pingora refuses before any filter (fork patch (e))
/// gets the edge's envelope and headers, never Pingora's bare `400` with `Server: Pingora`, and
/// the connection closes. Pingora's refusals and the pipeline's answer the same.
#[tokio::test]
async fn early_refusals_are_edge_errors() {
    let upstream = Upstream::ok().await;
    let edge = Running::start(upstream.addr, &[]).await;
    let cases: Vec<(&str, Vec<u8>, u16, &str)> = vec![
        // Pingora: the target's authority differs from Host.
        (
            "absolute-form, other authority",
            request("GET", "http://acc.example.invalid/acme/api/public/x", &[], b""),
            400,
            "INVALID_PATH",
        ),
        (
            "absolute-form with userinfo",
            request("GET", "http://user@app.example.test/acme/api/public/x", &[], b""),
            400,
            "INVALID_PATH",
        ),
        (
            "two Host headers",
            b"GET /acme/api/public/x HTTP/1.1\r\nHost: app.example.test\r\nHost: other.example.test\r\n\r\n".to_vec(),
            400,
            "BAD_REQUEST",
        ),
        (
            "malformed header line",
            b"GET /acme/api/public/x HTTP/1.1\r\nHost: app.example.test\r\nno colon here\r\n\r\n".to_vec(),
            400,
            "BAD_REQUEST",
        ),
        (
            "malformed request line",
            b"GET /acme/api/public/x HTTP/1.1 extra\r\nHost: app.example.test\r\n\r\n".to_vec(),
            400,
            "BAD_REQUEST",
        ),
        (
            "Content-Length and Transfer-Encoding (fork patch (c))",
            b"POST /acme/api/public/x HTTP/1.1\r\nHost: app.example.test\r\nContent-Length: 5\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n".to_vec(),
            400,
            "BAD_REQUEST",
        ),
        (
            "Content-Length not a number",
            b"POST /acme/api/public/x HTTP/1.1\r\nHost: app.example.test\r\nContent-Length: x\r\n\r\n".to_vec(),
            400,
            "BAD_REQUEST",
        ),
    ];
    for (what, bytes, status, code) in cases {
        let mut client = edge.connect().await;
        let _ = client.try_write(&bytes).await;
        let response = client.response().await.unwrap_or_else(|| panic!("{what}: no answer"));
        assert_early_error(&response, status, code, what);
        if code == "INVALID_PATH" {
            assert_eq!(
                response.json()["errors"][0]["detail"],
                "The request path is not in canonical form",
                "{what}"
            );
        }
        assert!(
            client.closed_within(PATIENCE).await,
            "{what}: the connection stayed open"
        );
    }
    assert!(upstream.seen().is_empty());

    // The pipeline answers an absolute-form target with the edge's own authority (step 5) the
    // same way, on a connection it keeps open.
    let response = edge.get("http://app.example.test/acme/api/public/x", &[]).await;
    assert_edge_error(&response, 400, "INVALID_PATH", "absolute-form, own authority");
    assert!(upstream.seen().is_empty());

    // A parsed head keeps its `Accept`; meta.path is the target without its query.
    let response = edge
        .send(&request(
            "GET",
            "http://acc.example.invalid/acme/api/public/x?q=1",
            &[("Accept", "application/vnd.api+json")],
            b"",
        ))
        .await;
    assert_early_error(&response, 400, "INVALID_PATH", "JSON:API Accept");
    assert_eq!(response.header("content-type"), Some("application/vnd.api+json"));
    assert_eq!(
        response.json()["errors"][0]["meta"]["path"],
        "http://acc.example.invalid/acme/api/public/x"
    );

    // HEAD: the headers only.
    let mut client = edge.connect().await;
    client
        .write(&request(
            "HEAD",
            "http://acc.example.invalid/acme/api/public/x",
            &[],
            b"",
        ))
        .await;
    let response = client.head_response().await.expect("an answer to HEAD");
    assert_eq!(response.status, 400);
    assert_edge_answer(&response, "HEAD");
    assert!(response.header("x-request-id").is_some());
    assert!(
        client.closed_within(PATIENCE).await,
        "HEAD: a body or an open connection"
    );
}

/// C28 (finding 1): no h2c, neither by prior knowledge nor by upgrade.
#[tokio::test]
async fn h2c_is_not_spoken() {
    let upstream = Upstream::ok().await;
    let edge = Running::start(upstream.addr, &[]).await;

    let mut client = edge.connect().await;
    let _ = client.try_write(b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n").await;
    let rest = tokio::time::timeout(PATIENCE, client.reader.read_to_end())
        .await
        .unwrap()
        .unwrap_or_default();
    assert!(
        rest.is_empty() || rest.starts_with(b"HTTP/1.1 4"),
        "prior knowledge answered {:?}",
        String::from_utf8_lossy(&rest[..rest.len().min(64)])
    );

    let response = edge
        .get(
            "/acme/api/public/x",
            &[
                ("Connection", "Upgrade, HTTP2-Settings"),
                ("Upgrade", "h2c"),
                ("HTTP2-Settings", "AAMAAABkAAQAAP__"),
            ],
        )
        .await;
    assert_ne!(response.status, 101);
    for seen in upstream.seen() {
        assert!(!seen.has_header("upgrade"));
        assert!(!seen.has_header("http2-settings"));
    }
}

/// R17 (finding 4): a head over 64 KiB is refused before the edge buffers more of it.
#[tokio::test]
async fn head_over_64_kib_is_refused_before_buffering() {
    let upstream = Upstream::ok().await;
    let edge = Running::start(upstream.addr, &[]).await;
    let mut client = edge.connect().await;
    // One byte over the 64 KiB cap and no end of head: the edge must answer without waiting for
    // the rest. Exactly 65537 bytes, so the edge has read them all when it answers and closes (a
    // close with unread bytes would reset the connection before the client reads the answer).
    let mut head = b"GET /acme/api/public/x HTTP/1.1\r\nHost: app.example.test\r\n".to_vec();
    let line = format!("X-Fill: {}\r\n", "a".repeat(1014));
    while head.len() + line.len() <= 65_537 {
        head.extend_from_slice(line.as_bytes());
    }
    head.resize(65_537, b'a');
    assert!(client.try_write(&head).await);
    let response = client.response().await.expect("an answer");
    // Fork patch (e): the edge's 431, with the setting's limit (16384 seeded), not Pingora's 400.
    assert_early_error(&response, 431, "REQUEST_HEADERS_TOO_LARGE", "head over 64 KiB");
    assert_eq!(
        response.json()["errors"][0]["detail"],
        "The request headers are larger than 16384 bytes"
    );
    assert!(client.closed_within(PATIENCE).await);
    assert!(upstream.seen().is_empty());
}

/// R17 (finding 4): a client that stops reading is closed after the write-idle timeout, and its
/// upstream connection is released.
#[tokio::test]
async fn stalled_reader_releases_the_upstream() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (released_tx, released_rx) = tokio::sync::oneshot::channel::<Instant>();
    tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut reader = common::Reader::new(&mut socket);
        let _ = reader.until(b"\r\n\r\n").await;
        drop(reader);
        let _ = socket
            .write_all(
                b"HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: 1073741824\r\n\r\n",
            )
            .await;
        let block = vec![b'x'; 64 * 1024];
        loop {
            if socket.write_all(&block).await.is_err() {
                let _ = released_tx.send(Instant::now());
                return;
            }
        }
    });
    let edge = Running::start(addr, &[("edge.downstream.write-idle-timeout-ms", json!(1000))]).await;
    let mut client = edge.connect().await;
    let started = Instant::now();
    client.write(&request("GET", "/acme/api/public/big", &[], b"")).await;
    // Never read.
    let released = tokio::time::timeout(Duration::from_secs(30), released_rx)
        .await
        .expect("the upstream connection was released")
        .unwrap();
    assert!(released.duration_since(started) < Duration::from_secs(20));
    drop(client);
}

/// R17 (finding 4): a body that trickles slower than the body-read idle timeout is closed.
#[tokio::test]
async fn trickled_body_is_closed() {
    let upstream = Upstream::ok().await;
    let edge = Running::start(
        upstream.addr,
        &[("edge.downstream.body-read-idle-timeout-ms", json!(1000))],
    )
    .await;
    let mut client = edge.connect().await;
    let started = Instant::now();
    client
        .write(&request(
            "POST",
            "/acme/api/public/upload",
            &[("Content-Length", "100")],
            b"0123456789",
        ))
        .await;
    let rest = tokio::time::timeout(PATIENCE, client.reader.read_to_end())
        .await
        .expect("the connection was closed");
    let waited = started.elapsed();
    assert!(rest.unwrap_or_default().is_empty(), "the edge answered");
    assert!(
        waited >= Duration::from_millis(900) && waited < Duration::from_secs(8),
        "closed after {waited:?}"
    );
}

/// A listener whose accept queue is full: a connect to it hangs.
async fn full_listener() -> (tokio::net::TcpListener, Vec<tokio::net::TcpStream>, SocketAddr) {
    let socket = tokio::net::TcpSocket::new_v4().unwrap();
    socket.bind("127.0.0.1:0".parse().unwrap()).unwrap();
    let addr = socket.local_addr().unwrap();
    let listener = socket.listen(0).unwrap();
    let mut held = Vec::new();
    for _ in 0..4 {
        match tokio::time::timeout(Duration::from_millis(200), tokio::net::TcpStream::connect(addr)).await {
            Ok(Ok(stream)) => held.push(stream),
            _ => break,
        }
    }
    (listener, held, addr)
}

/// R17: a connect that does not complete in time is `504`.
#[tokio::test]
async fn connect_timeout_is_504() {
    let (_listener, _held, addr) = full_listener().await;
    let edge = Running::start(addr, &[("edge.upstream.connect-timeout-ms", json!(300))]).await;
    let started = Instant::now();
    let response = edge.get("/acme/api/public/x", &[]).await;
    assert_eq!(response.status, 504, "{}", response.text());
    assert_eq!(response.json()["errors"][0]["code"], "UPSTREAM_TIMEOUT");
    assert!(started.elapsed() < Duration::from_secs(5));
}

/// R17: no response head within the read timeout is `504`.
#[tokio::test]
async fn read_timeout_is_504() {
    let upstream = Upstream::start(|_| Action::Hang).await;
    let edge = Running::start(upstream.addr, &[("edge.upstream.response-timeout-ms", json!(1000))]).await;
    let started = Instant::now();
    let response = edge.get("/acme/api/public/x", &[]).await;
    assert_eq!(response.status, 504);
    assert_eq!(response.json()["errors"][0]["code"], "UPSTREAM_TIMEOUT");
    let waited = started.elapsed();
    assert!(
        waited >= Duration::from_millis(900) && waited < Duration::from_secs(6),
        "{waited:?}"
    );
}

/// R17: a request body the upstream does not take within the write timeout is `504`
/// (`UPSTREAM_TIMEOUT`, classified as a write timeout). After a failed body write Pingora still
/// waits for an early upstream response (`proxy_h1.rs`, "send error, draining read buf"), so the
/// answer comes when the response timeout passes too (docs/pingora.md → Residuals).
#[tokio::test]
async fn write_timeout_is_504() {
    let logs = common::capture_logs();
    let upstream = Upstream::start(|_| Action::HangUnread).await;
    let edge = Running::start(
        upstream.addr,
        &[
            ("edge.upstream.write-timeout-ms", json!(1000)),
            ("edge.upstream.response-timeout-ms", json!(2000)),
            ("edge.request.max-body-bytes", json!(268_435_456)),
        ],
    )
    .await;
    let body_len: usize = 128 * 1024 * 1024;
    let mut client = edge.connect().await;
    client
        .write(
            format!(
                "POST /acme/api/public/upload HTTP/1.1\r\nHost: app.example.test\r\nContent-Length: {body_len}\r\n\r\n"
            )
            .as_bytes(),
        )
        .await;
    let common::Client { mut reader, mut writer } = client;
    let feeding = tokio::spawn(async move {
        let block = vec![b'x'; 256 * 1024];
        let mut sent = 0;
        while sent < body_len {
            if writer.write_all(&block).await.is_err() {
                return;
            }
            sent += block.len();
        }
        std::future::pending::<()>().await;
    });
    let response = tokio::time::timeout(Duration::from_secs(20), common::read_response(&mut reader, false))
        .await
        .expect("an answer")
        .unwrap()
        .expect("a response");
    feeding.abort();
    assert_eq!(response.status, 504);
    assert_eq!(response.json()["errors"][0]["code"], "UPSTREAM_TIMEOUT");
    let text = logs.text();
    assert!(
        text.lines()
            .any(|l| l.contains("upstream failure") && l.contains("WriteTimeout")),
        "the failure was not the write timeout"
    );
}

/// R17: a refused connection is `502` at once.
#[tokio::test]
async fn refused_connection_is_502() {
    let addr = {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.local_addr().unwrap()
    };
    let edge = Running::start(addr, &[]).await;
    let started = Instant::now();
    let response = edge.get("/acme/api/public/x", &[]).await;
    assert_eq!(response.status, 502);
    assert_eq!(response.json()["errors"][0]["code"], "UPSTREAM_UNAVAILABLE");
    assert!(started.elapsed() < Duration::from_secs(3));
}

/// R17: a route's `timeouts` override the platform default.
#[tokio::test]
async fn route_timeout_overrides_default() {
    let upstream = Upstream::start(|_| Action::Delay(Duration::from_secs(2), ok("late"))).await;
    let edge = Running::start(upstream.addr, &[("edge.upstream.response-timeout-ms", json!(1000))]).await;
    let (patient, default) = tokio::join!(
        edge.get("/acme/api/patient/x", &[]),
        edge.get("/acme/api/public/x", &[])
    );
    assert_eq!(patient.status, 200, "{}", patient.text());
    assert_eq!(patient.text(), "late");
    assert_eq!(default.status, 504);
}

/// R17: an `sse` route streams each event as it comes.
#[tokio::test]
async fn sse_streams_without_buffering() {
    let chunk = |text: &str| format!("{:x}\r\n{text}\r\n", text.len()).into_bytes();
    let mut first =
        b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n\r\n".to_vec();
    first.extend(chunk("data: one\n\n"));
    let parts = vec![
        (Duration::ZERO, first),
        (Duration::from_millis(1500), chunk("data: two\n\n")),
        (Duration::ZERO, b"0\r\n\r\n".to_vec()),
    ];
    let upstream = Upstream::start(move |_| Action::Stream(parts.clone())).await;
    let edge = Running::start(upstream.addr, &[]).await;
    let mut client = edge.connect().await;
    let started = Instant::now();
    client
        .write(&request(
            "GET",
            "/acme/api/events/feed",
            &[("Accept", "text/event-stream")],
            b"",
        ))
        .await;
    let one = tokio::time::timeout(Duration::from_secs(1), client.reader.until(b"data: one"))
        .await
        .expect("the first event before the second was sent")
        .unwrap();
    assert!(one.is_some());
    let first_at = started.elapsed();
    let two = tokio::time::timeout(PATIENCE, client.reader.until(b"data: two"))
        .await
        .unwrap()
        .unwrap();
    assert!(two.is_some());
    let second_at = started.elapsed();
    assert!(
        second_at - first_at >= Duration::from_millis(1000),
        "{first_at:?} {second_at:?}"
    );
}

/// kn-dev spec p4/06 C9–C11, C18: a derived module `sse` route through the listener. Core gets
/// the request without the caller's token and with the edge's assertion; each event passes as it
/// comes; the `module` profile replaces what the upstream sent.
#[tokio::test]
async fn module_sse_route_streams_under_the_module_profile() {
    let chunk = |text: &str| format!("{:x}\r\n{text}\r\n", text.len()).into_bytes();
    let mut first = b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: public, max-age=60\r\n\
        Content-Security-Policy: script-src *\r\nKn-Internal: x\r\nTransfer-Encoding: chunked\r\n\r\n"
        .to_vec();
    first.extend(chunk("data: one\n\n"));
    let parts = vec![
        (Duration::ZERO, first),
        (Duration::from_millis(1500), chunk("data: two\n\n")),
        (Duration::ZERO, b"0\r\n\r\n".to_vec()),
    ];
    let upstream = Upstream::start(move |_| Action::Stream(parts.clone())).await;
    let builder = EdgeBuilder::new();
    builder
        .core
        .set_module_routes(builder.tenant, Some(kn_edge_core::testing::module_routes()));
    let edge = Running::start_with(builder, upstream.addr, common::test_routes(), &[], Duration::ZERO).await;
    let token = edge.token();
    let mut client = edge.connect().await;
    let started = Instant::now();
    client
        .write(&request(
            "GET",
            "/acme/modules/acc-x/events?since=4",
            &[
                ("Authorization", &format!("Bearer {token}")),
                ("Accept", "text/event-stream"),
                ("Last-Event-ID", "4"),
            ],
            b"",
        ))
        .await;
    let head = tokio::time::timeout(Duration::from_secs(1), client.reader.until(b"\r\n\r\n"))
        .await
        .expect("the response head before the second event")
        .unwrap()
        .unwrap();
    let head = String::from_utf8_lossy(&head).to_ascii_lowercase();
    assert!(head.starts_with("http/1.1 200"), "{head}");
    assert!(
        head.contains("content-security-policy: sandbox; default-src 'none'; frame-ancestors 'none'"),
        "{head}"
    );
    assert!(head.contains("cache-control: no-store"), "{head}");
    assert!(head.contains("content-type: text/event-stream"), "{head}");
    assert!(
        !head.contains("public, max-age") && !head.contains("script-src") && !head.contains("kn-internal"),
        "{head}"
    );
    let one = tokio::time::timeout(Duration::from_secs(1), client.reader.until(b"data: one"))
        .await
        .expect("the first event before the second was sent")
        .unwrap();
    assert!(one.is_some());
    let first_at = started.elapsed();
    let two = tokio::time::timeout(PATIENCE, client.reader.until(b"data: two"))
        .await
        .unwrap()
        .unwrap();
    assert!(two.is_some());
    assert!(started.elapsed() - first_at >= Duration::from_millis(1000));

    let seen = upstream.wait_for(1).await;
    let core = &seen[0];
    assert_eq!(core.target(), b"/acme/modules/acc-x/events?since=4");
    assert!(!core.has_header("authorization"));
    assert!(core.has_header("kn-assertion"));
    assert_eq!(core.header("last-event-id").as_deref(), Some("4"));
    let raw = upstream.raw().concat();
    assert!(
        !raw.windows(token.len()).any(|w| w == token.as_bytes()),
        "the token reached core"
    );
}

/// The upstream closes its pooled connection when the second request arrives on it.
async fn stale_pool_upstream() -> Upstream {
    Upstream::start(|seen| {
        if seen.conn == 0 && seen.index == 1 {
            Action::Close
        } else {
            Action::Respond(ok("ok"))
        }
    })
    .await
}

/// R17: an idempotent request is retried once on a new connection when a pooled one is stale.
#[tokio::test]
async fn idempotent_retry_on_stale_pooled_connection() {
    let upstream = stale_pool_upstream().await;
    let edge = Running::start(upstream.addr, &[]).await;
    assert_eq!(edge.get("/acme/api/public/one", &[]).await.status, 200);
    let response = edge.get("/acme/api/public/two", &[]).await;
    assert_eq!(response.status, 200, "{}", response.text());
    assert_eq!(upstream.connections(), 2);
    let seen = upstream.wait_for(3).await;
    assert_eq!(seen.len(), 3);
}

/// R17: a `POST` is never retried.
#[tokio::test]
async fn post_is_never_retried() {
    let upstream = stale_pool_upstream().await;
    let edge = Running::start(upstream.addr, &[]).await;
    assert_eq!(edge.get("/acme/api/public/one", &[]).await.status, 200);
    let response = edge
        .send(&request("POST", "/acme/api/public/two", &[], b"{\"a\":1}"))
        .await;
    assert_eq!(response.status, 502);
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(upstream.connections(), 1);
    assert_eq!(upstream.seen().len(), 2);
}

/// Limits (finding 1): a chunked body that passes the limit mid-stream is `413`, the downstream
/// connection closes, and the upstream connection is never pooled.
#[tokio::test]
async fn over_limit_chunked_body_closes_both_connections() {
    let upstream = Upstream::ok().await;
    let edge = Running::start(upstream.addr, &[]).await;
    let mut client = edge.connect().await;
    client
        .write(b"POST /acme/api/small/upload HTTP/1.1\r\nHost: app.example.test\r\nTransfer-Encoding: chunked\r\n\r\n")
        .await;
    let chunk = format!("200\r\n{}\r\n", "y".repeat(512));
    for _ in 0..4 {
        let _ = client.try_write(chunk.as_bytes()).await;
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let _ = client.try_write(b"0\r\n\r\n").await;
    let response = client.response().await.expect("a 413");
    assert_eq!(response.status, 413);
    assert!(response.closes());
    assert!(client.closed_within(PATIENCE).await);
    assert_eq!(edge.get("/acme/api/public/next", &[]).await.status, 200);
    assert_eq!(upstream.connections(), 2, "the upstream connection was pooled");
}

/// Limits, lingering close (RFC 9112 §9.6): a declared length over the route's limit is `413`
/// before the body, and the edge reads and drops the body the client still sends, so the client
/// finishes writing, reads the `413` and then a clean end of stream, never a reset.
#[tokio::test]
async fn over_limit_declared_body_is_drained_before_the_close() {
    let upstream = Upstream::ok().await;
    let edge = Running::start(upstream.addr, &[]).await;
    let Client { mut reader, mut writer } = edge.connect().await;
    const CHUNK: usize = 65_536;
    const CHUNKS: usize = 64;
    let head = format!(
        "POST /acme/api/small/x HTTP/1.1\r\nHost: app.example.test\r\nContent-Length: {}\r\n\r\n",
        CHUNK * CHUNKS
    );
    writer.write_all(head.as_bytes()).await.unwrap();
    let body = tokio::spawn(async move {
        let chunk = vec![b'x'; CHUNK];
        for _ in 0..CHUNKS {
            writer.write_all(&chunk).await?;
        }
        Ok::<_, std::io::Error>(writer)
    });
    let response = tokio::time::timeout(PATIENCE, read_response(&mut reader, false))
        .await
        .expect("an answer in time")
        .expect("no reset before the answer")
        .expect("a 413");
    assert_eq!(response.status, 413);
    assert!(response.closes());
    let _writer = body.await.unwrap().expect("the whole body was written");
    let rest = tokio::time::timeout(PATIENCE, reader.read_to_end())
        .await
        .expect("the edge closed")
        .expect("a clean close, not a reset");
    assert!(rest.is_empty());
    assert!(upstream.seen().is_empty());
}

/// Strip: a `Connection` header that nominates a header the edge sets is `400`.
#[tokio::test]
async fn connection_nominating_an_edge_header_is_refused() {
    let upstream = Upstream::ok().await;
    let edge = Running::start(upstream.addr, &[]).await;
    let response = edge.get("/acme/api/public/x", &[("Connection", "x-request-id")]).await;
    assert_eq!(response.status, 400);
    assert!(upstream.seen().is_empty());
}

/// Listeners and trust: behind PROXY the client address is the PROXY source and the scheme is
/// `KN_EDGE_PUBLIC_SCHEME`.
#[tokio::test]
async fn proxy_listener_forwards_the_public_scheme() {
    let upstream = Upstream::ok().await;
    let builder = EdgeBuilder::new().proxy_required();
    let edge = Running::start_with(
        builder,
        upstream.addr,
        test_routes(),
        &[("edge.proxy-protocol.trusted-senders", json!(["127.0.0.1/32"]))],
        Duration::ZERO,
    )
    .await;
    let mut bytes = b"PROXY TCP4 203.0.113.7 10.0.0.1 51000 443\r\n".to_vec();
    bytes.extend(request(
        "GET",
        "/acme/api/public/x",
        &[("X-Forwarded-Proto", "http"), ("X-Forwarded-For", "198.51.100.1")],
        b"",
    ));
    let response = edge.send(&bytes).await;
    assert_eq!(response.status, 200, "{}", response.text());
    let seen = upstream.wait_for(1).await;
    assert_eq!(seen[0].header("x-forwarded-proto").as_deref(), Some("https"));
    assert_eq!(seen[0].header("x-forwarded-for").as_deref(), Some("203.0.113.7"));

    // Without a header the connection is closed without an answer.
    let mut client = edge.connect().await;
    client.write(&request("GET", "/acme/api/public/x", &[], b"")).await;
    assert!(client.closed_within(PATIENCE).await);
}

/// The request target reaches the upstream byte for byte.
#[tokio::test]
async fn raw_path_reaches_upstream_byte_for_byte() {
    let upstream = Upstream::ok().await;
    let edge = Running::start(upstream.addr, &[]).await;
    let target = "/acme/api/public/a%2Fb/c%20d/%E2%82%AC/x:y@z!$&'()*+,=?q=%7Bx%7D&y=a+b&z=&w=%2F/?";
    let response = edge.get(target, &[]).await;
    assert_eq!(response.status, 200, "{}", response.text());
    let seen = upstream.wait_for(1).await;
    assert_eq!(String::from_utf8_lossy(&seen[0].target()), target);
}

/// Authorization: a CORS preflight on an `upstream`-CORS route is forwarded without a
/// credential.
#[tokio::test]
async fn preflight_on_an_upstream_cors_route_skips_credentials() {
    let upstream = Upstream::ok().await;
    let edge = Running::start(upstream.addr, &[]).await;
    let response = edge
        .send(&request(
            "OPTIONS",
            "/acme/claim-links",
            &[
                ("Host", "auth.example.test"),
                ("Origin", "https://spa.example.test"),
                ("Access-Control-Request-Method", "POST"),
            ],
            b"",
        ))
        .await;
    assert_eq!(response.status, 200, "{}", response.text());
    let seen = upstream.wait_for(1).await;
    assert_eq!(seen[0].method(), "OPTIONS");
    assert!(!seen[0].has_header("authorization"));
}

/// Authorization: an `OPTIONS` that is not a preflight needs a credential on a `required` route.
#[tokio::test]
async fn other_options_on_a_required_route_needs_a_credential() {
    let upstream = Upstream::ok().await;
    let edge = Running::start(upstream.addr, &[]).await;
    let response = edge
        .send(&request(
            "OPTIONS",
            "/acme/claim-links",
            &[("Host", "auth.example.test")],
            b"",
        ))
        .await;
    assert_eq!(response.status, 401, "{}", response.text());
    assert!(upstream.seen().is_empty());
}

/// Listeners and trust: past `edge.downstream.max-connections` a new connection is closed at
/// accept.
#[tokio::test]
async fn connection_cap_closes_at_accept() {
    let upstream = Upstream::ok().await;
    let edge = Running::start(upstream.addr, &[("edge.downstream.max-connections", json!(100))]).await;
    let mut held = Vec::new();
    for _ in 0..100 {
        let mut client = edge.connect().await;
        client.write(&request("GET", "/acme/api/public/x", &[], b"")).await;
        assert_eq!(client.response().await.unwrap().status, 200);
        held.push(client);
    }
    let mut over = edge.connect().await;
    let _ = over.try_write(&request("GET", "/acme/api/public/x", &[], b"")).await;
    assert!(over.closed_within(PATIENCE).await, "the 101st connection was served");
    drop(held);
    // The slots come back.
    tokio::time::timeout(PATIENCE, async {
        loop {
            let mut client = Client::connect(edge.addr).await;
            if client.try_write(&request("GET", "/acme/api/public/x", &[], b"")).await
                && let Some(response) = client.response_within(PATIENCE, false).await
            {
                assert_eq!(response.status, 200);
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .unwrap();
}

/// Health and info are answered on the public listener, ahead of the route table.
#[tokio::test]
async fn health_is_served_on_the_public_listener() {
    let upstream = Upstream::ok().await;
    let routes = vec![public_route("test.public", "/api/public/**")];
    let edge = Running::start_with(EdgeBuilder::new(), upstream.addr, routes, &[], Duration::ZERO).await;
    let response = edge.get("/actuator/health/liveness", &[]).await;
    assert_eq!(response.status, 200, "{}", response.text());
    assert!(upstream.seen().is_empty());
}

/// Trace context: upstreams get the edge span's `traceparent`; a trusted client's trace is its
/// parent, an untrusted client's only a link (a new trace).
#[tokio::test]
async fn trace_context_is_the_edge_span() {
    use opentelemetry::trace::TracerProvider as _;
    use tracing_subscriber::layer::SubscriberExt as _;

    let provider = opentelemetry_sdk::trace::SdkTracerProvider::builder().build();
    let subscriber = tracing_subscriber::registry()
        .with(tracing_opentelemetry::layer().with_tracer(provider.tracer("kn-edge-test")));
    tracing::subscriber::set_global_default(subscriber).unwrap();

    let client_trace = "4bf92f3577b34da6a3ce929d0e0e4736";
    let traceparent = format!("00-{client_trace}-00f067aa0ba902b7-01");
    let parts = |value: &str| -> (String, String) {
        let fields: Vec<&str> = value.split('-').collect();
        assert_eq!(fields.len(), 4, "{value}");
        (fields[1].to_owned(), fields[2].to_owned())
    };

    // Untrusted: a new trace.
    let upstream = Upstream::ok().await;
    let edge = Running::start(upstream.addr, &[]).await;
    assert_eq!(
        edge.get("/acme/api/public/x", &[("traceparent", &traceparent)])
            .await
            .status,
        200
    );
    let seen = upstream.wait_for(1).await;
    let forwarded = seen[0].header("traceparent").expect("the edge's traceparent");
    let (trace, span) = parts(&forwarded);
    assert_ne!(trace, client_trace);
    assert_ne!(span, "00f067aa0ba902b7");

    // Trusted: the client's trace continues.
    let upstream = Upstream::ok().await;
    let edge = Running::start(upstream.addr, &[("edge.trusted-proxies", json!(["127.0.0.1/32"]))]).await;
    assert_eq!(
        edge.get("/acme/api/public/x", &[("traceparent", &traceparent)])
            .await
            .status,
        200
    );
    let seen = upstream.wait_for(1).await;
    let forwarded = seen[0].header("traceparent").expect("the edge's traceparent");
    let (trace, span) = parts(&forwarded);
    assert_eq!(trace, client_trace);
    assert_ne!(span, "00f067aa0ba902b7");
}

/// Spec p2/09a C5, X5, X6: no upstream `Kn-*` header reaches the client, on a `shell` route and
/// on an `api` route; on the `shell` route `Kn-Script-Hashes` fills the CSP's `{scriptHashes}`.
#[tokio::test]
async fn upstream_kn_headers_never_reach_the_client() {
    let hash = format!("'sha256-{}='", "A".repeat(43));
    let answer = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: 2\r\nKn-Anything: secret\r\n\
         KN-ASSERTION: forged\r\nKn-Script-Hashes: {hash}\r\nETag: \"1\"\r\n\r\nok"
    );
    let upstream = Upstream::start(move |_| Action::Respond(answer.clone().into_bytes())).await;
    let mut shell = public_route("test.shell", "/api/page/**");
    shell["responseHeaders"] = json!("shell");
    let mut routes = test_routes();
    routes.push(shell);
    let edge = Running::start_with(EdgeBuilder::new(), upstream.addr, routes, &[], Duration::ZERO).await;
    for (target, profile) in [("/acme/api/page/index.html", "shell"), ("/acme/api/public/x", "api")] {
        let response = edge.get(target, &[]).await;
        assert_eq!(response.status, 200, "{profile}: {}", response.text());
        for (name, _) in &response.headers {
            assert!(
                !name.to_ascii_lowercase().starts_with("kn-"),
                "{profile}: {name} reached the client"
            );
        }
        assert_eq!(response.header("etag"), Some("\"1\""), "{profile}");
        let csp = response.header("content-security-policy").unwrap();
        if profile == "shell" {
            assert!(
                csp.contains(&format!("script-src 'self' 'wasm-unsafe-eval' {hash}; style-src")),
                "{csp}"
            );
        } else {
            assert_eq!(csp, "default-src 'none'; frame-ancestors 'none'");
        }
    }
}

// ---------------------------------------------------------------------------------------------
// `ws` routes (kn-dev spec p2/02 E7–E10)

/// Reads the response head of a handshake on `reader`.
async fn handshake_response(client: &mut Client) -> common::Response {
    client.response().await.expect("a handshake response")
}

/// Writes `message` into an open tunnel and reads its echo.
async fn echo(client: &mut Client, message: &[u8]) {
    client.write(message).await;
    let echoed = tokio::time::timeout(PATIENCE, client.reader.exact(message.len()))
        .await
        .expect("the echo came back")
        .expect("the tunnel is open");
    assert_eq!(echoed, message);
}

/// E9, E10: the handshake reaches core with the upgrade, the protocols without the bearer entry,
/// no extension and no token; core's `101` reaches the client without its `Kn-*` headers, and the
/// tunnel carries bytes both ways.
#[tokio::test]
async fn ws_handshake_reaches_core_without_the_token() {
    let upstream = Upstream::start(|_| Action::Upgrade(common::switching_protocols())).await;
    let edge = Running::start(upstream.addr, &[]).await;
    let token = edge.token();
    let mut client = edge.connect().await;
    client
        .write(&common::ws_handshake(
            &token,
            &[("Sec-WebSocket-Extensions", "permessage-deflate; client_max_window_bits")],
        ))
        .await;
    let response = handshake_response(&mut client).await;
    assert_eq!(response.status, 101, "{}", response.head);
    assert_eq!(response.header("sec-websocket-protocol"), Some("kn.realtime.v1"));
    assert_eq!(response.header("sec-websocket-accept"), Some(common::WS_ACCEPT));
    assert!(response.header("kn-internal").is_none());
    assert!(response.header("x-request-id").is_some());
    echo(&mut client, b"\x81\x05hello").await;

    let seen = upstream.wait_for(1).await;
    let core = &seen[0];
    assert_eq!(core.target(), b"/acme/ws/realtime");
    assert_eq!(core.header("sec-websocket-protocol").as_deref(), Some("kn.realtime.v1"));
    assert_eq!(core.header("upgrade").as_deref(), Some("websocket"));
    assert_eq!(core.header("connection").as_deref(), Some("Upgrade"));
    assert_eq!(core.header("sec-websocket-key").as_deref(), Some(common::WS_KEY));
    assert_eq!(core.header("sec-websocket-version").as_deref(), Some("13"));
    assert!(!core.has_header("sec-websocket-extensions"));
    assert!(!core.has_header("authorization"));
    assert!(core.has_header("kn-assertion"));
    let raw = upstream.raw().concat();
    assert!(
        !raw.windows(token.len()).any(|w| w == token.as_bytes()),
        "the token reached core"
    );
}

/// E8: any status other than `101` from core passes through as a normal response.
#[tokio::test]
async fn non_101_from_core_passes_through() {
    let body = r#"{"errors":[{"status":"400","code":"BAD_REQUEST"}]}"#;
    let refusal = format!(
        "HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    let upstream = Upstream::start(move |_| Action::Respond(refusal.clone().into_bytes())).await;
    let edge = Running::start(upstream.addr, &[]).await;
    let response = edge.send(&common::ws_handshake(&edge.token(), &[])).await;
    assert_eq!(response.status, 400);
    assert_eq!(response.text(), body);
    assert!(response.header("x-request-id").is_some());
    assert_eq!(upstream.seen().len(), 1);
}

/// E7: a plain GET on a `ws` route is `400` and never reaches core.
#[tokio::test]
async fn plain_get_on_ws_route_is_400_and_not_forwarded() {
    let upstream = Upstream::ok().await;
    let edge = Running::start(upstream.addr, &[]).await;
    let token = edge.token();
    let response = edge
        .get("/acme/ws/realtime", &[("Authorization", &format!("Bearer {token}"))])
        .await;
    assert_eq!(response.status, 400);
    assert_eq!(response.json()["errors"][0]["detail"], "WebSocket upgrade required");
    assert_eq!(upstream.connections(), 0);
}

/// E8: the tunnel ends at `edge.upstream.ws-idle-timeout-ms` once no byte moves.
#[tokio::test]
async fn ws_tunnel_ends_at_idle_timeout() {
    let upstream = Upstream::start(|_| Action::Upgrade(common::switching_protocols())).await;
    let edge = Running::start(upstream.addr, &[("edge.upstream.ws-idle-timeout-ms", json!(1000))]).await;
    let mut client = edge.connect().await;
    client.write(&common::ws_handshake(&edge.token(), &[])).await;
    assert_eq!(handshake_response(&mut client).await.status, 101);
    // A live tunnel stays open past the timeout while bytes move.
    for _ in 0..3 {
        tokio::time::sleep(Duration::from_millis(500)).await;
        echo(&mut client, b"\x81\x02hi").await;
    }
    let quiet = Instant::now();
    assert!(
        client.closed_within(Duration::from_secs(10)).await,
        "the idle tunnel was not closed"
    );
    let waited = quiet.elapsed();
    assert!(waited >= Duration::from_millis(900), "closed after {waited:?}");
}

/// One socket of the burst: the handshake, an echo at once, and an echo after 700 ms (the
/// upgrade race reset tunnels within ~600 ms of opening, spike i).
async fn burst_socket(addr: SocketAddr, handshake: &[u8], i: usize) -> Result<(), String> {
    use tokio::io::AsyncReadExt as _;
    let mut stream = tokio::net::TcpStream::connect(addr)
        .await
        .map_err(|e| format!("connect: {e}"))?;
    stream.set_nodelay(true).map_err(|e| e.to_string())?;
    stream
        .write_all(handshake)
        .await
        .map_err(|e| format!("handshake: {e}"))?;
    let mut head = Vec::new();
    let mut byte = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        match stream.read(&mut byte).await {
            Ok(1) => head.push(byte[0]),
            Ok(_) => return Err("closed before the 101".into()),
            Err(e) => return Err(format!("101: {:?}", e.kind())),
        }
    }
    if !head.starts_with(b"HTTP/1.1 101 ") {
        return Err(String::from_utf8_lossy(&head)
            .lines()
            .next()
            .unwrap_or_default()
            .to_owned());
    }
    for (delay, n) in [(Duration::ZERO, 1), (Duration::from_millis(700), 2)] {
        tokio::time::sleep(delay).await;
        let message = format!("socket-{i}-message-{n};");
        stream
            .write_all(message.as_bytes())
            .await
            .map_err(|e| format!("write {n}: {:?}", e.kind()))?;
        let mut echoed = vec![0u8; message.len()];
        stream
            .read_exact(&mut echoed)
            .await
            .map_err(|e| format!("echo {n}: {:?}", e.kind()))?;
        if echoed != message.as_bytes() {
            return Err(format!("echo {n} differs"));
        }
    }
    Ok(())
}

/// E8, spec p1/10 M2: 2,000 sockets opened in one burst through the real listener all tunnel,
/// with zero resets (fork patch (f), docs/pingora.md).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn ws_burst_2000_no_resets() {
    const SOCKETS: usize = 2000;
    let upstream = Upstream::start(|_| Action::Upgrade(common::switching_protocols())).await;
    let edge = Running::start(upstream.addr, &[]).await;
    let handshake = std::sync::Arc::new(common::ws_handshake(&edge.token(), &[]));
    let mut sockets = tokio::task::JoinSet::new();
    for i in 0..SOCKETS {
        let (handshake, addr) = (handshake.clone(), edge.addr);
        sockets.spawn(async move {
            tokio::time::timeout(Duration::from_secs(60), burst_socket(addr, &handshake, i))
                .await
                .unwrap_or_else(|_| Err("timed out".into()))
        });
    }
    let mut failures = Vec::new();
    while let Some(result) = sockets.join_next().await {
        if let Err(failure) = result.unwrap() {
            failures.push(failure);
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {SOCKETS} sockets failed: {:?}",
        failures.len(),
        &failures[..failures.len().min(20)]
    );
    assert_eq!(upstream.connections(), SOCKETS);
}

/// The time before the forward shows in the trace (staging, 2026-12-02: requests waited up to
/// 1.5 s with no span to say where): the entry span covers the decision, `edge.decide` and its
/// steps are its children, and `edge.upstream.connect` says how long the request waited for an
/// upstream connection and whether it was a pooled one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn entry_span_holds_the_decision_and_the_upstream_connect() {
    let traced = kn_telemetry::testing::Traced::new();
    tracing::dispatcher::set_global_default(traced.dispatch().clone()).unwrap();
    let upstream = Upstream::ok().await;
    let edge = Running::start(upstream.addr, &[]).await;
    let bearer = format!("Bearer {}", edge.token());
    for _ in 0..2 {
        let response = edge.get("/acme/api/users", &[("Authorization", &bearer)]).await;
        assert_eq!(response.status, 200, "{}", response.text());
    }
    let seen = upstream.wait_for(2).await;

    // A span is exported when it closes, and the entry span closes after the response has gone
    // out (the edge's logging phase): the client can read its answer before the second entry
    // span is recorded. Wait for both, under a deadline.
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let spans = loop {
        let spans = traced.spans();
        if spans.iter().filter(|s| s.name == "edge.request").count() >= 2 || std::time::Instant::now() >= deadline {
            break spans;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    };
    let named = |name: &str| spans.iter().filter(|s| s.name == name).collect::<Vec<_>>();
    let entries = named("edge.request");
    assert_eq!(
        entries.len(),
        2,
        "{:?}",
        spans.iter().map(|s| &s.name).collect::<Vec<_>>()
    );
    let reused = |span: &&opentelemetry_sdk::trace::SpanData| {
        span.attributes
            .iter()
            .find(|kv| kv.key.as_str() == "reused")
            .map(|kv| kv.value.to_string())
    };
    let mut reuses = Vec::new();
    for entry in &entries {
        let id = entry.span_context.span_id();
        let child = |name: &str, parent| {
            spans
                .iter()
                .find(|s| s.name == name && s.parent_span_id == parent)
                .unwrap_or_else(|| panic!("no {name} under its parent"))
        };
        let decide = child("edge.decide", id);
        assert!(decide.start_time >= entry.start_time && decide.end_time <= entry.end_time);
        child("edge.authenticate", decide.span_context.span_id());
        let connect = child("edge.upstream.connect", id);
        assert!(connect.start_time >= decide.end_time);
        reuses.push(reused(&connect));
        // The upstream's parent is still the entry span.
        assert!(
            seen.iter()
                .any(|s| s.header("traceparent").is_some_and(|t| t.contains(&id.to_string())))
        );
    }
    reuses.sort();
    assert_eq!(reuses, [Some("false".to_owned()), Some("true".to_owned())]);
}

// Kn-dev spec p9/10 R22: the custom hosts' TLS listener.

mod tls {
    use std::sync::Arc;

    use jiff::{SignedDuration, Timestamp};
    use kn_edge_core::hosts::{CUSTOM_HOSTS, CustomHost};
    use kn_edge_core::settings::TLS_KEY_READ_INTERVAL;
    use kn_edge_core::testing::{self, CUSTOM_HOST, EdgeBuilder};
    use kn_nats::config::ConfigChange;
    use kn_nats::testing::config_delivery;
    use serde_json::{Value, json};

    use super::common::{Running, TlsClient, Upstream, request};

    fn valid_for(hours: i64) -> Timestamp {
        Timestamp::now() + SignedDuration::from_hours(hours)
    }

    /// An edge with both listeners, [`CUSTOM_HOST`] held by `acme` with a certificate for
    /// generation 1, and the platform `settings`.
    async fn edge(upstream: &Upstream, settings: &[(&str, Value)]) -> (Running, CustomHost) {
        let builder = EdgeBuilder::new().tls_listener();
        let row = builder.core.add_custom_host(CUSTOM_HOST, builder.tenant);
        builder.core.set_certificate(CUSTOM_HOST, 1, valid_for(24));
        (Running::start_tls(builder, upstream.addr, settings).await, row)
    }

    async fn connect(running: &Running, sni: Option<&str>) -> std::io::Result<TlsClient> {
        TlsClient::connect(running.tls_addr.unwrap(), sni).await
    }

    fn get(host: &str) -> Vec<u8> {
        request("GET", "/api/public/a", &[("host", host)], b"")
    }

    /// The handler a delivery for `row`'s domain runs (rule 3: the only way the registry and the
    /// certificate cache change).
    async fn deliver(running: &Running, row: &CustomHost, change: ConfigChange) {
        running
            .edge
            .dispatcher()
            .deliver(config_delivery(CUSTOM_HOSTS, None, row.domain_id, change))
            .await
            .unwrap();
    }

    /// An SNI that is not a custom host, or none at all, fails the handshake with the alert
    /// `unrecognized_name`: there is no default certificate.
    #[tokio::test]
    async fn tls_unknown_sni_fails_with_unrecognized_name() {
        let upstream = Upstream::ok().await;
        let (running, _) = edge(&upstream, &[]).await;
        for sni in [Some("other.example.test"), Some(testing::APP_HOST), None] {
            let error = connect(&running, sni).await.err().expect("refused");
            assert!(testing::is_unrecognized_name(&error), "{sni:?}: {error}");
        }
        assert_eq!(running.builder.core.certificate_reads(), 0);
        // The custom host itself is served.
        let mut client = connect(&running, Some(CUSTOM_HOST)).await.unwrap();
        assert_eq!(client.send(&get(CUSTOM_HOST)).await.unwrap().status, 200);
        assert_eq!(upstream.seen()[0].target(), b"/acme/api/public/a");
    }

    /// With the TLS listener configured, the plain listener answers a custom host `421`; the
    /// platform host is unchanged there.
    #[tokio::test]
    async fn tls_plain_listener_misdirects_a_custom_host() {
        let upstream = Upstream::ok().await;
        let (running, _) = edge(&upstream, &[]).await;
        let misdirected = running.get("/api/public/a", &[("host", CUSTOM_HOST)]).await;
        assert_eq!(misdirected.status, 421);
        assert_eq!(misdirected.json()["errors"][0]["code"], "MISDIRECTED_REQUEST");
        assert_eq!(running.get("/acme/api/public/a", &[]).await.status, 200);
        assert_eq!(upstream.seen().len(), 1);
        // On the TLS listener, a `Host` other than the SNI is `421` too.
        let mut client = connect(&running, Some(CUSTOM_HOST)).await.unwrap();
        let crossed = client.send(&get(testing::APP_HOST)).await.unwrap();
        assert_eq!(crossed.status, 421);
    }

    /// A certificate past its `notAfter` is never presented, whether core answers it or it was
    /// cached while valid.
    #[tokio::test]
    async fn tls_expired_certificate_is_never_presented() {
        let upstream = Upstream::ok().await;
        let (running, _) = edge(&upstream, &[(TLS_KEY_READ_INTERVAL, json!(0))]).await;
        let core = &running.builder.core;
        core.set_certificate(CUSTOM_HOST, 1, Timestamp::now() - SignedDuration::from_hours(1));
        let error = connect(&running, Some(CUSTOM_HOST)).await.err().expect("refused");
        assert!(testing::is_unrecognized_name(&error), "{error}");

        // Valid for two seconds: presented and cached, then never again.
        core.set_certificate(CUSTOM_HOST, 1, Timestamp::now() + SignedDuration::from_secs(2));
        connect(&running, Some(CUSTOM_HOST)).await.unwrap();
        assert_eq!(running.edge.certificates().cached_hosts(), vec![CUSTOM_HOST.to_owned()]);
        tokio::time::sleep(std::time::Duration::from_millis(2500)).await;
        let error = connect(&running, Some(CUSTOM_HOST)).await.err().expect("refused");
        assert!(testing::is_unrecognized_name(&error), "{error}");
        assert!(running.edge.certificates().cached_hosts().is_empty());
    }

    /// The host's next delivery drops its cached certificate, and the next handshake reads it
    /// again.
    #[tokio::test]
    async fn tls_cache_is_dropped_by_a_delivery() {
        let upstream = Upstream::ok().await;
        let (running, row) = edge(&upstream, &[(TLS_KEY_READ_INTERVAL, json!(0))]).await;
        let core = &running.builder.core;
        connect(&running, Some(CUSTOM_HOST)).await.unwrap();
        connect(&running, Some(CUSTOM_HOST)).await.unwrap();
        assert_eq!(core.certificate_reads(), 1);
        assert_eq!(running.edge.certificates().cached_hosts(), vec![CUSTOM_HOST.to_owned()]);

        deliver(&running, &row, ConfigChange::Updated).await;
        assert!(running.edge.certificates().cached_hosts().is_empty());
        let first = connect(&running, Some(CUSTOM_HOST)).await.unwrap().leaf;
        assert_eq!(core.certificate_reads(), 2);

        // A renewed certificate is presented after its delivery.
        core.set_certificate(CUSTOM_HOST, 1, valid_for(48));
        deliver(&running, &row, ConfigChange::Updated).await;
        let renewed = connect(&running, Some(CUSTOM_HOST)).await.unwrap().leaf;
        assert_ne!(first, renewed);
    }

    /// A certificate of another generation than the registry's is presented but never cached.
    #[tokio::test]
    async fn tls_stale_generation_is_not_cached() {
        let upstream = Upstream::ok().await;
        let (running, row) = edge(&upstream, &[(TLS_KEY_READ_INTERVAL, json!(0))]).await;
        let core = &running.builder.core;
        // The host changed holder (generation 2); core still holds generation 1's certificate.
        core.bump_custom_host(CUSTOM_HOST);
        deliver(&running, &row, ConfigChange::Updated).await;
        connect(&running, Some(CUSTOM_HOST)).await.unwrap();
        connect(&running, Some(CUSTOM_HOST)).await.unwrap();
        assert_eq!(core.certificate_reads(), 2);
        assert!(running.edge.certificates().cached_hosts().is_empty());
        // Generation 2's certificate is cached.
        core.set_certificate(CUSTOM_HOST, 2, valid_for(24));
        connect(&running, Some(CUSTOM_HOST)).await.unwrap();
        connect(&running, Some(CUSTOM_HOST)).await.unwrap();
        assert_eq!(core.certificate_reads(), 3);
        assert_eq!(running.edge.certificates().cached_hosts(), vec![CUSTOM_HOST.to_owned()]);
    }

    /// Concurrent handshakes of one host make one certificate read, and one host's key is read
    /// at most once per `edge.tls.key-read-min-interval-seconds`.
    #[tokio::test]
    async fn tls_key_reads_are_single_flight_and_spaced() {
        let upstream = Upstream::ok().await;
        let (running, row) = edge(&upstream, &[(TLS_KEY_READ_INTERVAL, json!(3600))]).await;
        let core = running.builder.core.clone();
        core.delay_certificates(std::time::Duration::from_millis(300));
        let running = Arc::new(running);
        let handshakes: Vec<_> = (0..6)
            .map(|_| {
                let running = running.clone();
                tokio::spawn(async move { connect(&running, Some(CUSTOM_HOST)).await.is_ok() })
            })
            .collect();
        for handshake in handshakes {
            assert!(handshake.await.unwrap());
        }
        assert_eq!(core.certificate_reads(), 1);

        // A delivery drops the entry; the next read would come inside the interval: refused.
        deliver(&running, &row, ConfigChange::Updated).await;
        let error = connect(&running, Some(CUSTOM_HOST)).await.err().expect("refused");
        assert!(testing::is_unrecognized_name(&error), "{error}");
        assert_eq!(core.certificate_reads(), 1);
    }

    /// A host that leaves the registry is `421` on a connection that was open before.
    #[tokio::test]
    async fn tls_a_host_that_left_misdirects_on_an_open_connection() {
        let upstream = Upstream::ok().await;
        let (running, row) = edge(&upstream, &[]).await;
        let mut client = connect(&running, Some(CUSTOM_HOST)).await.unwrap();
        assert_eq!(client.send(&get(CUSTOM_HOST)).await.unwrap().status, 200);
        running.builder.core.remove_custom_host(CUSTOM_HOST);
        deliver(&running, &row, ConfigChange::Deleted).await;
        assert_eq!(client.send(&get(CUSTOM_HOST)).await.unwrap().status, 421);
        assert_eq!(upstream.seen().len(), 1);
    }

    /// The SNI is compared as `Host` is: case and one trailing dot do not matter.
    #[tokio::test]
    async fn tls_sni_is_normalized() {
        let upstream = Upstream::ok().await;
        let (running, _) = edge(&upstream, &[]).await;
        for sni in ["Portal.Example.TEST", "portal.example.test."] {
            let mut client = connect(&running, Some(sni)).await.unwrap();
            let host = format!("{}.", CUSTOM_HOST.to_ascii_uppercase());
            assert_eq!(client.send(&get(&host)).await.unwrap().status, 200, "{sni}");
        }
    }
}
