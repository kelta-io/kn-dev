//! Test upstreams for spike (i): an HTTP echo server (also speaks h2c prior knowledge), a
//! WebSocket echo + broadcast endpoint, a slow SSE token stream, large-body sink/source, and a
//! raw HTTP/1 request recorder that reports the request head byte-for-byte.

use std::collections::BTreeMap;
use std::convert::Infallible;
use std::net::SocketAddr;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Query, Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{any, get, post};
use futures_util::{SinkExt, StreamExt};
use http_body_util::BodyExt;
use serde::Deserialize;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::broadcast;

#[derive(Clone)]
pub struct AppState {
    pub id: String,
    pub bcast: broadcast::Sender<Message>,
}

pub fn now_ns() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0)
}

pub fn router(id: &str) -> Router {
    let (bcast, _) = broadcast::channel(1024);
    let state = AppState {
        id: id.to_string(),
        bcast,
    };
    Router::new()
        .route("/api/slow", any(slow))
        .route("/api/sse", get(sse))
        .route("/api/ai/chat/stream", any(sse))
        .route("/api/upload", post(upload))
        .route("/api/download", get(download))
        .route("/ws/echo", get(ws_echo))
        .route("/ws/broadcast", get(ws_broadcast))
        .route("/api/modules/demo/ws", get(ws_echo))
        .fallback(echo)
        .with_state(state)
}

/// Serve the axum router on `listener` (HTTP/1.1 and h2c prior knowledge).
pub async fn serve_http(listener: TcpListener, id: &str) {
    let app = router(id);
    axum::serve(listener, app).await.ok();
}

pub async fn spawn_http(id: &str) -> SocketAddr {
    let l = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = l.local_addr().expect("addr");
    let id = id.to_string();
    tokio::spawn(async move { serve_http(l, &id).await });
    addr
}

pub async fn spawn_raw() -> SocketAddr {
    let l = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = l.local_addr().expect("addr");
    tokio::spawn(serve_raw(l));
    addr
}

async fn echo(State(st): State<AppState>, req: Request) -> Response {
    let (parts, body) = req.into_parts();
    let mut headers: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (k, v) in parts.headers.iter() {
        headers
            .entry(k.as_str().to_string())
            .or_default()
            .push(String::from_utf8_lossy(v.as_bytes()).into_owned());
    }
    let body_len = match body.collect().await {
        Ok(b) => b.to_bytes().len(),
        Err(_) => 0,
    };
    let out = serde_json::json!({
        "upstream": st.id,
        "method": parts.method.as_str(),
        "uri": parts.uri.to_string(),
        "version": format!("{:?}", parts.version),
        "headers": headers,
        "body_len": body_len,
    });
    json_response(StatusCode::OK, out)
}

fn json_response(code: StatusCode, v: serde_json::Value) -> Response {
    let mut r = Response::new(Body::from(v.to_string()));
    *r.status_mut() = code;
    r.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    r
}

#[derive(Deserialize)]
struct SlowQ {
    ms: Option<u64>,
}

async fn slow(State(st): State<AppState>, Query(q): Query<SlowQ>) -> Response {
    tokio::time::sleep(Duration::from_millis(q.ms.unwrap_or(1000))).await;
    json_response(StatusCode::OK, serde_json::json!({"upstream": st.id, "slept": true}))
}

#[derive(Deserialize)]
struct SseQ {
    /// number of events; 0 = endless
    n: Option<u64>,
    interval_ms: Option<u64>,
    /// delay before the first event
    first_ms: Option<u64>,
    /// padding bytes per event
    pad: Option<usize>,
}

/// A slow token stream like an AI chat: `id`, `event: token`, `data: {"i","t_ns"}`. `t_ns` is the
/// upstream wall clock just before the chunk is handed to hyper, so the client can compute
/// per-event proxy latency on the same host.
async fn sse(Query(q): Query<SseQ>) -> Response {
    let n = q.n.unwrap_or(10);
    let interval = Duration::from_millis(q.interval_ms.unwrap_or(100));
    let first = Duration::from_millis(q.first_ms.unwrap_or(0));
    let pad = "x".repeat(q.pad.unwrap_or(0));
    let stream = futures_util::stream::unfold(0u64, move |i| {
        let pad = pad.clone();
        async move {
            if n != 0 && i >= n {
                return None;
            }
            tokio::time::sleep(if i == 0 { first } else { interval }).await;
            let chunk = format!(
                "id: {i}\nevent: token\ndata: {{\"i\":{i},\"t_ns\":{},\"pad\":\"{pad}\"}}\n\n",
                now_ns()
            );
            Some((Ok::<Bytes, Infallible>(Bytes::from(chunk)), i + 1))
        }
    });
    let mut r = Response::new(Body::from_stream(stream));
    let h = r.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static("text/event-stream"));
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    r
}

async fn upload(State(st): State<AppState>, req: Request) -> Response {
    let mut body = req.into_body().into_data_stream();
    let mut bytes: u64 = 0;
    let mut sum: u64 = 0xcbf29ce484222325;
    while let Some(chunk) = body.next().await {
        match chunk {
            Ok(c) => {
                bytes += c.len() as u64;
                for b in c.iter() {
                    sum = (sum ^ u64::from(*b)).wrapping_mul(0x100000001b3);
                }
            }
            Err(e) => {
                return json_response(
                    StatusCode::BAD_REQUEST,
                    serde_json::json!({"error": e.to_string(), "bytes": bytes}),
                );
            }
        }
    }
    json_response(
        StatusCode::OK,
        serde_json::json!({"upstream": st.id, "bytes": bytes, "fnv": format!("{sum:016x}")}),
    )
}

/// Deterministic body pattern shared by the upload/download tests.
pub fn pattern_byte(offset: u64) -> u8 {
    (offset % 251) as u8
}

pub fn fnv_of_pattern(len: u64) -> String {
    let mut sum: u64 = 0xcbf29ce484222325;
    for i in 0..len {
        sum = (sum ^ u64::from(pattern_byte(i))).wrapping_mul(0x100000001b3);
    }
    format!("{sum:016x}")
}

#[derive(Deserialize)]
struct DlQ {
    bytes: u64,
}

async fn download(Query(q): Query<DlQ>) -> Response {
    const CHUNK: u64 = 64 * 1024;
    let total = q.bytes;
    let stream = futures_util::stream::unfold(0u64, move |off| async move {
        if off >= total {
            return None;
        }
        let len = CHUNK.min(total - off);
        let v: Vec<u8> = (off..off + len).map(pattern_byte).collect();
        Some((Ok::<Bytes, Infallible>(Bytes::from(v)), off + len))
    });
    let mut r = Response::new(Body::from_stream(stream));
    r.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/octet-stream"),
    );
    r
}

async fn ws_echo(ws: WebSocketUpgrade) -> impl IntoResponse {
    ws.max_message_size(64 << 20)
        .max_frame_size(64 << 20)
        .on_upgrade(|mut socket: WebSocket| async move {
            while let Some(Ok(msg)) = socket.recv().await {
                match msg {
                    Message::Text(_) | Message::Binary(_) => {
                        if socket.send(msg).await.is_err() {
                            break;
                        }
                    }
                    Message::Close(_) => break,
                    _ => {}
                }
            }
        })
}

async fn ws_broadcast(State(st): State<AppState>, ws: WebSocketUpgrade) -> impl IntoResponse {
    ws.on_upgrade(move |socket: WebSocket| async move {
        let (mut tx, mut rx) = socket.split();
        let mut sub = st.bcast.subscribe();
        let pubr = st.bcast.clone();
        let writer = tokio::spawn(async move {
            while let Ok(m) = sub.recv().await {
                if tx.send(m).await.is_err() {
                    break;
                }
            }
        });
        while let Some(Ok(msg)) = rx.next().await {
            match msg {
                Message::Text(_) | Message::Binary(_) => {
                    let _ = pubr.send(msg);
                }
                Message::Close(_) => break,
                _ => {}
            }
        }
        writer.abort();
    })
}

/// Raw HTTP/1 recorder: answers every request with `{"head": "<request head as received>"}`.
/// No parsing beyond finding `\r\n\r\n` and `Content-Length`, so the reported request line is
/// exactly the bytes the proxy put on the wire.
pub async fn serve_raw(listener: TcpListener) {
    loop {
        let Ok((mut s, _)) = listener.accept().await else {
            continue;
        };
        tokio::spawn(async move {
            let mut buf: Vec<u8> = Vec::with_capacity(4096);
            loop {
                // read one request head
                let head_end = loop {
                    if let Some(p) = find(&buf, b"\r\n\r\n") {
                        break p + 4;
                    }
                    if buf.len() > 64 * 1024 {
                        return;
                    }
                    let mut tmp = [0u8; 4096];
                    match s.read(&mut tmp).await {
                        Ok(0) | Err(_) => return,
                        Ok(n) => buf.extend_from_slice(&tmp[..n]),
                    }
                };
                let head = String::from_utf8_lossy(&buf[..head_end]).into_owned();
                let cl = head
                    .lines()
                    .find_map(|l| {
                        let (k, v) = l.split_once(':')?;
                        k.trim()
                            .eq_ignore_ascii_case("content-length")
                            .then(|| v.trim().parse::<usize>().ok())
                            .flatten()
                    })
                    .unwrap_or(0);
                while buf.len() < head_end + cl {
                    let mut tmp = [0u8; 4096];
                    match s.read(&mut tmp).await {
                        Ok(0) | Err(_) => return,
                        Ok(n) => buf.extend_from_slice(&tmp[..n]),
                    }
                }
                buf.drain(..head_end + cl);
                let body = serde_json::json!({ "head": head }).to_string();
                let resp = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{}",
                    body.len(),
                    body
                );
                if s.write_all(resp.as_bytes()).await.is_err() {
                    return;
                }
            }
        });
    }
}

fn find(h: &[u8], n: &[u8]) -> Option<usize> {
    h.windows(n.len()).position(|w| w == n)
}
