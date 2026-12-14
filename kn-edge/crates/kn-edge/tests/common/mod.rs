//! The adapter's integration harness: the edge's public listener in process (kn-service's
//! `Process`, the [`kn_edge::intake`], a loaded [`EdgeBuilder`] edge), a raw HTTP/1.1 client, and
//! a raw upstream that records every request byte for byte. Every name is fake; every key is
//! generated at run time.

#![allow(dead_code, clippy::unwrap_used, clippy::expect_used, missing_docs, unreachable_pub)]

use std::net::SocketAddr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use kn_edge::{AdapterOptions, BUILD};
use kn_edge_core::Edge;
use kn_edge_core::bootstrap::{UpstreamUrl, Upstreams};
use kn_edge_core::testing::{EdgeBuilder, route_feed};
use kn_service::timings::Timings;
use kn_service::{Exit, Process, Readiness, Routes, Service, SignalSender, Signals};
use serde_json::{Value, json};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;

/// How long a test waits for something that should happen at once.
pub const PATIENCE: Duration = Duration::from_secs(10);

/// The tenant slug of [`EdgeBuilder`].
pub const SLUG: &str = "acme";

// ---------------------------------------------------------------------------------------------
// Routes

/// A public tenant route to kn-core.
pub fn public_route(id: &str, path: &str) -> Value {
    json!({"id": id, "owner": "core", "base": "root", "tenant": true, "path": path,
        "target": {"service": "kn-core"}, "auth": "public"})
}

/// The Phase 1 route table plus `extra`.
pub fn feed_with(extra: Vec<Value>) -> Value {
    let mut feed = route_feed(2);
    feed["routes"].as_array_mut().unwrap().extend(extra);
    feed
}

/// The test routes: `/api/public/**` (public), `/api/small/**` (1 KiB body limit),
/// `/api/patient/**` (read timeout 5 s), `/api/events/**` (`sse`).
pub fn test_routes() -> Vec<Value> {
    let mut small = public_route("test.small", "/api/small/**");
    small["maxBodyBytes"] = json!(1024);
    let mut patient = public_route("test.patient", "/api/patient/**");
    patient["timeouts"] = json!({"readMs": 5000});
    let mut events = public_route("test.events", "/api/events/**");
    events["kind"] = json!("sse");
    vec![public_route("test.public", "/api/public/**"), small, patient, events]
}

/// The `Sec-WebSocket-Accept` of [`WS_KEY`] (RFC 6455 §1.3's example).
pub const WS_ACCEPT: &str = "s3pPLMBiTxaQ9kYGzzhZRbK+xOo=";
/// A `Sec-WebSocket-Key`.
pub const WS_KEY: &str = "dGhlIHNhbXBsZSBub25jZQ==";

/// Core's `101` to a `kn.realtime.v1` handshake, with a `Kn-*` header the edge removes.
pub fn switching_protocols() -> Vec<u8> {
    format!(
        "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\
         Sec-WebSocket-Accept: {WS_ACCEPT}\r\nSec-WebSocket-Protocol: kn.realtime.v1\r\n\
         Kn-Internal: x\r\n\r\n"
    )
    .into_bytes()
}

/// The opening handshake of the realtime socket of [`SLUG`], the token in the subprotocol.
pub fn ws_handshake(token: &str, extra: &[(&str, &str)]) -> Vec<u8> {
    let protocols = format!("kn.realtime.v1, kn.bearer.{token}");
    let mut headers = vec![
        ("Upgrade", "websocket"),
        ("Connection", "Upgrade"),
        ("Sec-WebSocket-Version", "13"),
        ("Sec-WebSocket-Key", WS_KEY),
        ("Sec-WebSocket-Protocol", protocols.as_str()),
    ];
    headers.extend_from_slice(extra);
    request("GET", &format!("/{SLUG}/ws/realtime"), &headers, b"")
}

// ---------------------------------------------------------------------------------------------
// The edge in process

/// Upstream addresses: every service at `addr`.
pub fn upstreams_at(addr: SocketAddr) -> Upstreams {
    let url = || Some(UpstreamUrl::parse(&format!("http://{addr}")).unwrap());
    Upstreams {
        core: url(),
        notify: url(),
        identity: url(),
        identity_internal: url(),
        shell: url(),
        cli: url(),
    }
}

/// The edge's public listener, served by kn-service's `Process` (no axum listener).
pub struct Running {
    pub builder: EdgeBuilder,
    pub edge: Edge,
    pub addr: SocketAddr,
    /// The custom hosts' TLS listener, when started with [`Running::start_tls`].
    pub tls_addr: Option<SocketAddr>,
    pub readiness: Readiness,
    signals: SignalSender,
    process: Option<JoinHandle<Exit>>,
}

/// Shutdown timings for tests: `drain` before the listener stops, a 10 s deadline.
pub fn timings(drain: Duration) -> Timings {
    Timings {
        drain_delay: drain,
        shutdown_deadline: Duration::from_secs(10),
        health_check_timeout: Duration::from_secs(1),
        backoff_initial: Duration::from_millis(50),
        backoff_max: Duration::from_millis(200),
    }
}

impl Running {
    /// The edge of `builder` (its registries loaded) with `routes` added, every upstream at
    /// `upstream`, and the platform `settings`.
    pub async fn start(upstream: SocketAddr, settings: &[(&str, Value)]) -> Self {
        Self::start_with(EdgeBuilder::new(), upstream, test_routes(), settings, Duration::ZERO).await
    }

    pub async fn start_with(
        builder: EdgeBuilder,
        upstream: SocketAddr,
        routes: Vec<Value>,
        settings: &[(&str, Value)],
        drain: Duration,
    ) -> Self {
        Self::start_listeners(builder, upstream, routes, settings, drain, false).await
    }

    /// [`Running::start_with`] plus the custom hosts' TLS listener (kn-dev spec p9/10 R22);
    /// `builder` should be [`EdgeBuilder::tls_listener`].
    pub async fn start_tls(builder: EdgeBuilder, upstream: SocketAddr, settings: &[(&str, Value)]) -> Self {
        Self::start_listeners(builder, upstream, test_routes(), settings, Duration::ZERO, true).await
    }

    async fn start_listeners(
        builder: EdgeBuilder,
        upstream: SocketAddr,
        routes: Vec<Value>,
        settings: &[(&str, Value)],
        drain: Duration,
        tls: bool,
    ) -> Self {
        let builder = builder.upstreams(upstreams_at(upstream));
        builder.core.set_routes(feed_with(routes));
        for (key, value) in settings {
            builder.layers.set_platform_value(key, value.clone());
        }
        let edge = builder.build_loaded().await;
        let listener = kn_edge::bind("127.0.0.1:0".parse().unwrap()).unwrap();
        let addr = listener.local_addr().unwrap();
        let mut service = Service::new(BUILD.name, Routes::new())
            .intake(kn_edge::intake(
                &edge,
                listener,
                AdapterOptions { upstream_pool_max: 16 },
            ))
            .timings(timings(drain));
        let mut tls_addr = None;
        if tls {
            let listener = kn_edge::bind("127.0.0.1:0".parse().unwrap()).unwrap();
            tls_addr = Some(listener.local_addr().unwrap());
            service = service.intake(kn_edge::tls_intake(
                &edge,
                listener,
                AdapterOptions { upstream_pool_max: 16 },
            ));
        }
        let process = Process::new(BUILD).timings(timings(drain)).service(service);
        let readiness = process.readiness();
        let (signals, receiver) = Signals::channel();
        let process = tokio::spawn(process.run(Vec::new(), receiver));
        tokio::time::timeout(PATIENCE, async {
            while !readiness.is_ready() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the edge became ready");
        Self {
            builder,
            edge,
            addr,
            tls_addr,
            readiness,
            signals,
            process: Some(process),
        }
    }

    /// A new client connection.
    pub async fn connect(&self) -> Client {
        Client::connect(self.addr).await
    }

    /// One request on a new connection; the response.
    pub async fn send(&self, request: &[u8]) -> Response {
        let mut client = self.connect().await;
        client.write(request).await;
        client.response().await.expect("a response")
    }

    /// `GET target` with `headers` on a new connection.
    pub async fn get(&self, target: &str, headers: &[(&str, &str)]) -> Response {
        self.send(&request("GET", target, headers, b"")).await
    }

    /// The bearer token of the builder's user.
    pub fn token(&self) -> String {
        self.builder.token()
    }

    /// Sends SIGTERM (kn-service's signal channel).
    pub fn sigterm(&self) {
        self.signals.send();
    }

    /// Waits for the process to exit.
    pub async fn exit(&mut self, within: Duration) -> Exit {
        let process = self.process.take().unwrap();
        tokio::time::timeout(within, process)
            .await
            .expect("the process exited")
            .unwrap()
    }
}

/// A request with `Host` (unless given), `Content-Length` for a non-empty body, and `headers`.
pub fn request(method: &str, target: &str, headers: &[(&str, &str)], body: &[u8]) -> Vec<u8> {
    let mut out = format!("{method} {target} HTTP/1.1\r\n");
    if !headers.iter().any(|(n, _)| n.eq_ignore_ascii_case("host")) {
        out.push_str("Host: app.example.test\r\n");
    }
    for (name, value) in headers {
        out.push_str(&format!("{name}: {value}\r\n"));
    }
    if !body.is_empty() && !headers.iter().any(|(n, _)| n.eq_ignore_ascii_case("content-length")) {
        out.push_str(&format!("Content-Length: {}\r\n", body.len()));
    }
    out.push_str("\r\n");
    let mut out = out.into_bytes();
    out.extend_from_slice(body);
    out
}

// ---------------------------------------------------------------------------------------------
// A raw HTTP/1.1 client

/// A buffered reader over a socket half.
pub struct Reader<R> {
    inner: R,
    buf: Vec<u8>,
}

impl<R: AsyncRead + Unpin> Reader<R> {
    pub fn new(inner: R) -> Self {
        Self { inner, buf: Vec::new() }
    }

    /// Reads more bytes; `false` at end of stream.
    async fn fill(&mut self) -> std::io::Result<bool> {
        let mut chunk = [0u8; 16 * 1024];
        let n = self.inner.read(&mut chunk).await?;
        self.buf.extend_from_slice(&chunk[..n]);
        Ok(n > 0)
    }

    /// Everything up to and including `delimiter`.
    pub async fn until(&mut self, delimiter: &[u8]) -> std::io::Result<Option<Vec<u8>>> {
        loop {
            if let Some(at) = find(&self.buf, delimiter) {
                return Ok(Some(self.buf.drain(..at + delimiter.len()).collect()));
            }
            if !self.fill().await? {
                return Ok(None);
            }
        }
    }

    pub async fn exact(&mut self, n: usize) -> std::io::Result<Vec<u8>> {
        while self.buf.len() < n {
            if !self.fill().await? {
                return Err(std::io::ErrorKind::UnexpectedEof.into());
            }
        }
        Ok(self.buf.drain(..n).collect())
    }

    pub async fn read_to_end(&mut self) -> std::io::Result<Vec<u8>> {
        while self.fill().await? {}
        Ok(std::mem::take(&mut self.buf))
    }

    /// A chunked body, decoded (trailers skipped).
    pub async fn chunked(&mut self) -> std::io::Result<Vec<u8>> {
        let mut body = Vec::new();
        loop {
            let line = self.until(b"\r\n").await?.ok_or(std::io::ErrorKind::UnexpectedEof)?;
            let size = String::from_utf8_lossy(&line[..line.len() - 2]);
            let size = size.split(';').next().unwrap_or_default().trim();
            let size = usize::from_str_radix(size, 16).map_err(|_| std::io::ErrorKind::InvalidData)?;
            if size == 0 {
                loop {
                    let trailer = self.until(b"\r\n").await?.ok_or(std::io::ErrorKind::UnexpectedEof)?;
                    if trailer == b"\r\n" {
                        return Ok(body);
                    }
                }
            }
            body.extend(self.exact(size).await?);
            self.exact(2).await?;
        }
    }

    /// The bytes already buffered.
    pub fn buffered(&self) -> &[u8] {
        &self.buf
    }

    /// The buffered bytes, else the next read; empty at end of stream.
    pub async fn some(&mut self) -> std::io::Result<Vec<u8>> {
        if self.buf.is_empty() {
            self.fill().await?;
        }
        Ok(std::mem::take(&mut self.buf))
    }
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

/// A parsed response.
#[derive(Debug, Clone)]
pub struct Response {
    pub status: u16,
    pub head: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Response {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    pub fn headers_named(&self, name: &str) -> Vec<&str> {
        self.headers
            .iter()
            .filter(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
            .collect()
    }

    pub fn closes(&self) -> bool {
        self.header("connection")
            .is_some_and(|v| v.eq_ignore_ascii_case("close"))
    }

    pub fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or(Value::Null)
    }

    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
}

/// Reads one response head and its body (`head_request`: no body).
pub async fn read_response<R: AsyncRead + Unpin>(
    reader: &mut Reader<R>,
    head_request: bool,
) -> std::io::Result<Option<Response>> {
    let Some(head) = reader.until(b"\r\n\r\n").await? else {
        return Ok(None);
    };
    let head = String::from_utf8_lossy(&head).into_owned();
    let mut lines = head.split("\r\n");
    let status_line = lines.next().unwrap_or_default();
    let status: u16 = status_line
        .split(' ')
        .nth(1)
        .and_then(|s| s.parse().ok())
        .ok_or(std::io::ErrorKind::InvalidData)?;
    let headers: Vec<(String, String)> = lines
        .filter(|l| !l.is_empty())
        .filter_map(|l| l.split_once(':'))
        .map(|(n, v)| (n.trim().to_owned(), v.trim().to_owned()))
        .collect();
    let mut response = Response {
        status,
        head,
        headers,
        body: Vec::new(),
    };
    if head_request || status < 200 || status == 204 || status == 304 {
        return Ok(Some(response));
    }
    if response
        .header("transfer-encoding")
        .is_some_and(|v| v.to_ascii_lowercase().contains("chunked"))
    {
        response.body = reader.chunked().await?;
    } else if let Some(length) = response.header("content-length") {
        let length: usize = length.parse().map_err(|_| std::io::ErrorKind::InvalidData)?;
        response.body = reader.exact(length).await?;
    } else {
        response.body = reader.read_to_end().await?;
    }
    Ok(Some(response))
}

/// A client connection.
pub struct Client {
    pub reader: Reader<tokio::net::tcp::OwnedReadHalf>,
    pub writer: tokio::net::tcp::OwnedWriteHalf,
}

impl Client {
    pub async fn connect(addr: SocketAddr) -> Self {
        let stream = TcpStream::connect(addr).await.unwrap();
        stream.set_nodelay(true).unwrap();
        let (read, write) = stream.into_split();
        Self {
            reader: Reader::new(read),
            writer: write,
        }
    }

    pub async fn write(&mut self, bytes: &[u8]) {
        self.writer.write_all(bytes).await.unwrap();
    }

    /// Writes, ignoring a closed connection.
    pub async fn try_write(&mut self, bytes: &[u8]) -> bool {
        self.writer.write_all(bytes).await.is_ok()
    }

    /// The next response, within [`PATIENCE`]; `None` when the connection closed first.
    pub async fn response(&mut self) -> Option<Response> {
        self.response_within(PATIENCE, false).await
    }

    pub async fn head_response(&mut self) -> Option<Response> {
        self.response_within(PATIENCE, true).await
    }

    pub async fn response_within(&mut self, within: Duration, head_request: bool) -> Option<Response> {
        match tokio::time::timeout(within, read_response(&mut self.reader, head_request)).await {
            Ok(Ok(response)) => response,
            Ok(Err(_)) => None,
            Err(_) => panic!("no response within {within:?}"),
        }
    }

    /// Whether the edge closed the connection within `within` without sending anything more.
    pub async fn closed_within(&mut self, within: Duration) -> bool {
        match tokio::time::timeout(within, self.reader.read_to_end()).await {
            Ok(Ok(rest)) => rest.is_empty(),
            Ok(Err(_)) => true,
            Err(_) => false,
        }
    }
}

// ---------------------------------------------------------------------------------------------
// A raw upstream

/// What the raw upstream does with a request once its head is read.
#[derive(Clone, Debug)]
pub enum Action {
    /// Read the body, then write these bytes; close after a `Connection: close` response.
    Respond(Vec<u8>),
    /// Read the body, wait, then respond.
    Delay(Duration, Vec<u8>),
    /// Read the body, then hold the connection without answering.
    Hang,
    /// Hold the connection without reading the body or answering.
    HangUnread,
    /// Read the body, then close without answering.
    Close,
    /// Read the body, then write each part after its delay, then close.
    Stream(Vec<(Duration, Vec<u8>)>),
    /// Write this response (a `101`), then echo every byte the edge sends until it closes.
    Upgrade(Vec<u8>),
}

/// One request the upstream read.
#[derive(Clone, Debug)]
pub struct Seen {
    /// The connection's index (in accept order).
    pub conn: usize,
    /// The request's index on its connection.
    pub index: usize,
    /// The head, byte for byte.
    pub head: Vec<u8>,
    /// The body, decoded.
    pub body: Vec<u8>,
}

impl Seen {
    pub fn method(&self) -> String {
        self.request_line().split(' ').next().unwrap_or_default().to_owned()
    }

    /// The request target, byte for byte.
    pub fn target(&self) -> Vec<u8> {
        let line_end = find(&self.head, b"\r\n").unwrap_or(self.head.len());
        let line = &self.head[..line_end];
        let first = line.iter().position(|b| *b == b' ').map_or(0, |p| p + 1);
        let last = line.iter().rposition(|b| *b == b' ').unwrap_or(line.len());
        line[first..last].to_vec()
    }

    pub fn request_line(&self) -> String {
        let text = String::from_utf8_lossy(&self.head);
        text.split("\r\n").next().unwrap_or_default().to_owned()
    }

    pub fn headers(&self) -> Vec<(String, String)> {
        String::from_utf8_lossy(&self.head)
            .split("\r\n")
            .skip(1)
            .filter_map(|l| l.split_once(':'))
            .map(|(n, v)| (n.trim().to_owned(), v.trim().to_owned()))
            .collect()
    }

    pub fn header(&self, name: &str) -> Option<String> {
        self.headers()
            .into_iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v)
    }

    pub fn has_header(&self, name: &str) -> bool {
        self.header(name).is_some()
    }
}

type Handler = Arc<dyn Fn(&Seen) -> Action + Send + Sync>;

/// A raw HTTP/1.1 upstream on loopback that records what it reads.
pub struct Upstream {
    pub addr: SocketAddr,
    seen: Arc<Mutex<Vec<Seen>>>,
    raw: Arc<Mutex<Vec<Vec<u8>>>>,
    connections: Arc<AtomicUsize>,
    task: JoinHandle<()>,
}

impl Drop for Upstream {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// `200 OK` with a text body.
pub fn ok(body: &str) -> Vec<u8> {
    format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    )
    .into_bytes()
}

impl Upstream {
    /// An upstream that answers every request `200 ok`.
    pub async fn ok() -> Self {
        Self::start(|_| Action::Respond(ok("ok"))).await
    }

    pub async fn start(handler: impl Fn(&Seen) -> Action + Send + Sync + 'static) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let raw = Arc::new(Mutex::new(Vec::new()));
        let connections = Arc::new(AtomicUsize::new(0));
        let handler: Handler = Arc::new(handler);
        let task = {
            let (seen, raw, connections) = (seen.clone(), raw.clone(), connections.clone());
            tokio::spawn(async move {
                while let Ok((socket, _)) = listener.accept().await {
                    let conn = connections.fetch_add(1, Ordering::SeqCst);
                    raw.lock().unwrap().push(Vec::new());
                    let (seen, raw, handler) = (seen.clone(), raw.clone(), handler.clone());
                    tokio::spawn(upstream_connection(socket, conn, seen, raw, handler));
                }
            })
        };
        Self {
            addr,
            seen,
            raw,
            connections,
            task,
        }
    }

    pub fn seen(&self) -> Vec<Seen> {
        self.seen.lock().unwrap().clone()
    }

    pub fn connections(&self) -> usize {
        self.connections.load(Ordering::SeqCst)
    }

    /// Every byte each connection received.
    pub fn raw(&self) -> Vec<Vec<u8>> {
        self.raw.lock().unwrap().clone()
    }

    /// Waits until `n` requests were seen.
    pub async fn wait_for(&self, n: usize) -> Vec<Seen> {
        tokio::time::timeout(PATIENCE, async {
            loop {
                let seen = self.seen();
                if seen.len() >= n {
                    return seen;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the upstream saw the requests")
    }
}

/// Records what `R` reads into `log`.
struct Logged<R> {
    inner: R,
    log: Arc<Mutex<Vec<Vec<u8>>>>,
    conn: usize,
}

impl<R: AsyncRead + Unpin> AsyncRead for Logged<R> {
    fn poll_read(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        let before = buf.filled().len();
        let polled = std::pin::Pin::new(&mut self.inner).poll_read(cx, buf);
        if polled.is_ready() {
            let read = buf.filled()[before..].to_vec();
            let conn = self.conn;
            if let Some(log) = self.log.lock().unwrap().get_mut(conn) {
                log.extend(read);
            }
        }
        polled
    }
}

async fn upstream_connection(
    socket: TcpStream,
    conn: usize,
    seen: Arc<Mutex<Vec<Seen>>>,
    raw: Arc<Mutex<Vec<Vec<u8>>>>,
    handler: Handler,
) {
    let (read, mut write) = socket.into_split();
    let mut reader = Reader::new(Logged {
        inner: read,
        log: raw,
        conn,
    });
    let mut index = 0;
    loop {
        let Ok(Some(head)) = reader.until(b"\r\n\r\n").await else {
            return;
        };
        let mut request = Seen {
            conn,
            index,
            head,
            body: Vec::new(),
        };
        index += 1;
        let action = handler(&request);
        if matches!(action, Action::HangUnread) {
            seen.lock().unwrap().push(request);
            hold(write, reader).await;
            return;
        }
        let chunked = request
            .header("transfer-encoding")
            .is_some_and(|v| v.to_ascii_lowercase().contains("chunked"));
        let body = if chunked {
            reader.chunked().await
        } else {
            let length = request
                .header("content-length")
                .and_then(|v| v.parse().ok())
                .unwrap_or(0);
            reader.exact(length).await
        };
        let Ok(body) = body else {
            seen.lock().unwrap().push(request);
            return;
        };
        request.body = body;
        seen.lock().unwrap().push(request);
        match action {
            Action::Respond(bytes) => {
                if write.write_all(&bytes).await.is_err() {
                    return;
                }
                if find(&bytes.to_ascii_lowercase(), b"connection: close").is_some() {
                    return;
                }
            }
            Action::Delay(delay, bytes) => {
                tokio::time::sleep(delay).await;
                if write.write_all(&bytes).await.is_err() {
                    return;
                }
            }
            Action::Hang | Action::HangUnread => {
                hold(write, reader).await;
                return;
            }
            Action::Close => return,
            Action::Upgrade(bytes) => {
                if write.write_all(&bytes).await.is_err() {
                    return;
                }
                loop {
                    match reader.some().await {
                        Ok(bytes) if !bytes.is_empty() => {
                            if write.write_all(&bytes).await.is_err() {
                                return;
                            }
                        }
                        _ => return,
                    }
                }
            }
            Action::Stream(parts) => {
                for (delay, bytes) in parts {
                    tokio::time::sleep(delay).await;
                    if write.write_all(&bytes).await.is_err() {
                        return;
                    }
                    let _ = write.flush().await;
                }
                return;
            }
        }
    }
}

/// Holds a connection open, reading nothing, until the peer closes it or the test ends.
async fn hold<W: AsyncWrite + Unpin, R>(write: W, reader: R) {
    let _keep = (write, reader);
    std::future::pending::<()>().await;
}

// ---------------------------------------------------------------------------------------------
// Logs

/// Captures every log line (Pingora's `log` records included, through `tracing-log`) of this
/// test process. nextest runs each test in its own process.
pub fn capture_logs() -> kn_edge_core::testing::LogBuffer {
    let buffer = kn_edge_core::testing::LogBuffer::default();
    let writer = buffer.clone();
    tracing_subscriber::fmt()
        .with_max_level(tracing::Level::TRACE)
        .with_writer(move || writer.clone())
        .with_ansi(false)
        .try_init()
        .expect("the test's subscriber");
    buffer
}

// ---------------------------------------------------------------------------------------------
// The `kn-edge` binary

/// What the stub core answered on its forwarding side.
#[derive(Clone, Debug)]
pub struct Forwarded {
    pub method: String,
    pub target: String,
    pub headers: http::HeaderMap,
}

/// A `kn-edge serve` process over NATS (Docker), a stub core (internal API and forwarded
/// requests) and a stub kn-identity (JWKS).
pub struct Binary {
    pub builder: EdgeBuilder,
    pub addr: SocketAddr,
    pub health: SocketAddr,
    pub forwarded: Arc<Mutex<Vec<Forwarded>>>,
    child: std::process::Child,
    _nats: kn_nats::testing::NatsServer,
    _core: JoinHandle<()>,
    _identity: JoinHandle<()>,
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

async fn serve_router(router: axum::Router) -> (SocketAddr, JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let task = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    (addr, task)
}

impl Binary {
    /// Starts the stack and waits until the edge is ready. A forwarded path containing `/slow`
    /// is answered after 3 s.
    pub async fn start() -> Self {
        Self::start_with(|_| {}).await
    }

    /// [`Binary::start`], with `prepare` changing the fakes before the binary loads from them.
    pub async fn start_with(prepare: impl FnOnce(&EdgeBuilder)) -> Self {
        let nats = kn_nats::testing::NatsServer::start();
        let client = kn_nats::Nats::connect(&nats.config(), "kn-edge-test", kn_nats::NatsOptions::default()).unwrap();
        client.wait_connected(PATIENCE).await.unwrap();
        kn_nats::streams::provision(&client, &kn_nats::streams::CORE_STREAMS, |d| d.defaults())
            .await
            .unwrap();
        kn_nats::buckets::provision(&client, &kn_nats::buckets::CORE_BUCKETS)
            .await
            .unwrap();

        let builder = EdgeBuilder::new();
        builder.core.set_routes(feed_with(test_routes()));
        prepare(&builder);
        let forwarded: Arc<Mutex<Vec<Forwarded>>> = Arc::default();
        let recorder = {
            let forwarded = forwarded.clone();
            axum::Router::new().fallback(move |request: axum::extract::Request| {
                let forwarded = forwarded.clone();
                async move {
                    let target = request
                        .uri()
                        .path_and_query()
                        .map(|p| p.as_str().to_owned())
                        .unwrap_or_default();
                    forwarded.lock().unwrap().push(Forwarded {
                        method: request.method().as_str().to_owned(),
                        target: target.clone(),
                        headers: request.headers().clone(),
                    });
                    if target.contains("/slow") {
                        tokio::time::sleep(Duration::from_secs(3)).await;
                    }
                    "core"
                }
            })
        };
        let (core_addr, core) = serve_router(builder.core_router().merge(recorder)).await;
        let (identity_addr, identity) = serve_router(builder.identity_router()).await;

        let port = free_port();
        let health_port = free_port();
        let mut command = std::process::Command::new(env!("CARGO_BIN_EXE_kn-edge"));
        command
            .arg("serve")
            .env_clear()
            .env("NATS_URL", nats.url())
            .env("KN_INTERNAL_TOKEN", kn_edge_core::testing::INTERNAL_TOKEN)
            .env("KELTA_AUTH_ISSUER_URI", builder.issuer_base())
            .env("SERVER_PORT", port.to_string())
            .env("KN_EDGE_HEALTH_PORT", health_port.to_string())
            .env("KN_EDGE_THREADS", "2")
            .env("KN_CORE_URL", format!("http://{core_addr}"))
            .env("KN_NOTIFY_URL", format!("http://{core_addr}"))
            .env("KN_IDENTITY_URL", format!("http://{identity_addr}"))
            .env("KN_IDENTITY_INTERNAL_URL", format!("http://{identity_addr}"))
            .env(
                "KN_EDGE_ASSERTION_SIGNING_KEY",
                kn_edge_core::testing::signing_key_pem(),
            )
            .stdin(std::process::Stdio::null());
        let child = command.spawn().expect("the kn-edge binary starts");
        let binary = Self {
            builder,
            addr: SocketAddr::from(([127, 0, 0, 1], port)),
            health: SocketAddr::from(([127, 0, 0, 1], health_port)),
            forwarded,
            child,
            _nats: nats,
            _core: core,
            _identity: identity,
        };
        binary.wait_ready(Duration::from_secs(60)).await;
        binary
    }

    /// The status of `GET path` on a new connection to `addr`, or `None` when nothing answers.
    pub async fn status_of(addr: SocketAddr, path: &str) -> Option<u16> {
        let stream = tokio::time::timeout(Duration::from_secs(2), TcpStream::connect(addr))
            .await
            .ok()?
            .ok()?;
        let (read, mut write) = stream.into_split();
        write.write_all(&request("GET", path, &[], b"")).await.ok()?;
        let mut reader = Reader::new(read);
        tokio::time::timeout(Duration::from_secs(5), read_response(&mut reader, false))
            .await
            .ok()?
            .ok()?
            .map(|r| r.status)
    }

    async fn wait_ready(&self, within: Duration) {
        tokio::time::timeout(within, async {
            loop {
                if Self::status_of(self.addr, "/actuator/health/readiness").await == Some(200) {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        })
        .await
        .expect("kn-edge became ready");
    }

    pub async fn connect(&self) -> Client {
        Client::connect(self.addr).await
    }

    /// Sends SIGTERM to the process.
    pub fn sigterm(&self) {
        let status = std::process::Command::new("kill")
            .args(["-TERM", &self.child.id().to_string()])
            .status()
            .unwrap();
        assert!(status.success());
    }

    /// Waits for the exit code.
    pub async fn exit_code(&mut self, within: Duration) -> Option<i32> {
        let deadline = std::time::Instant::now() + within;
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                return status.code();
            }
            assert!(
                std::time::Instant::now() < deadline,
                "kn-edge did not exit within {within:?}"
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }
}

impl Drop for Binary {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// A client connection to the TLS listener (kn-dev spec p9/10 R22).
pub struct TlsClient {
    pub reader: Reader<tokio::io::ReadHalf<tokio_rustls::client::TlsStream<TcpStream>>>,
    pub writer: tokio::io::WriteHalf<tokio_rustls::client::TlsStream<TcpStream>>,
    /// The leaf certificate the edge presented (DER).
    pub leaf: Vec<u8>,
}

impl TlsClient {
    /// A handshake with `sni` (`None`: no SNI) offering `http/1.1`; the client's error when the
    /// edge refuses it.
    pub async fn connect(addr: SocketAddr, sni: Option<&str>) -> std::io::Result<Self> {
        let tcp = TcpStream::connect(addr).await?;
        let connector = kn_edge_core::testing::tls_client(&[b"http/1.1"]);
        let stream = tokio::time::timeout(
            PATIENCE,
            connector.connect(kn_edge_core::testing::server_name(sni), tcp),
        )
        .await
        .expect("the handshake ended")?;
        let leaf = stream.get_ref().1.peer_certificates().unwrap()[0].to_vec();
        let (read, write) = tokio::io::split(stream);
        Ok(Self {
            reader: Reader::new(read),
            writer: write,
            leaf,
        })
    }

    /// One request and its response on this connection.
    pub async fn send(&mut self, request: &[u8]) -> Option<Response> {
        self.writer.write_all(request).await.ok()?;
        match tokio::time::timeout(PATIENCE, read_response(&mut self.reader, false)).await {
            Ok(Ok(response)) => response,
            Ok(Err(_)) => None,
            Err(_) => panic!("no response within {PATIENCE:?}"),
        }
    }
}
