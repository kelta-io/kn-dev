//! The module route proxy (kn-dev spec p4/06 C13–C21) on the core process as `serve` wires it:
//! an installed module whose base URL is a recording HTTPS server, called through
//! `/{slug}/modules/{moduleId}/…` with the assertions the edge signs. The tests live here for
//! the install fixture; `crate::modules_it::route_calls` and `crate::modules_it::streams` run
//! them under the names the spec's test map gives.

use std::time::Instant;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::protocol::Role;
use tokio_tungstenite::tungstenite::{self, Message};

use super::super::module_calls::{ModuleStream, Scripted, Seen};
use super::super::vault::Lines;
use super::*;

const MODULE: &str = "acc-x";
const WAIT: Duration = Duration::from_secs(10);

fn route(key: &str, path: &str, methods: &[&str], extra: Value) -> Value {
    let mut route = json!({ "key": key, "path": path, "methods": methods });
    if let (Some(route), Some(extra)) = (route.as_object_mut(), extra.as_object()) {
        route.extend(extra.clone());
    }
    route
}

fn required(permission: &str) -> Value {
    json!({ "auth": "required", "permission": permission })
}

fn version<'a>(version: &'a str, routes: Value) -> Version<'a> {
    version_of(MODULE, version, routes)
}

/// [`version`] of the module `id`.
fn version_of<'a>(id: &'a str, version: &'a str, routes: Value) -> Version<'a> {
    Version {
        id,
        version,
        files: vec![json!({
            "path": "module-routes.json",
            "content": json!({ "formatVersion": 1, "routes": routes }).to_string()
        })],
        permissions: json!({ "system": [], "objects": [], "fields": [] }),
    }
}

/// The usual routes: one of each kind and auth.
fn routes() -> Value {
    json!([
        route("plans", "/plans", &["GET"], required("API_ACCESS")),
        route("orders", "/orders/**", &["GET", "POST", "PUT"], required("API_ACCESS")),
        route("admin", "/admin", &["GET"], required("MANAGE_USERS")),
        route("hook", "/webhooks/stripe", &["POST"], json!({ "auth": "public" })),
        route(
            "events",
            "/events",
            &["GET"],
            json!({ "auth": "required", "permission": "API_ACCESS", "kind": "sse" })
        ),
        route(
            "live",
            "/live",
            &["GET"],
            json!({ "auth": "required", "permission": "API_ACCESS", "kind": "ws" })
        ),
    ])
}

/// One request to core as the edge forwards it.
struct Call<'a> {
    method: Method,
    /// Below the module prefix, query included.
    target: &'a str,
    user: Option<Uuid>,
    amr: &'a str,
    headers: Vec<(&'a str, &'a str)>,
    body: Option<Vec<u8>>,
    cip: Option<&'a str>,
    /// `cexp` and `cjti`: what the edge signs on an `sse` or `ws` route, and on an acting route
    /// for an access token (kn-dev spec p5/01 C13).
    credential: Option<(i64, String)>,
    /// `cexp` and `cpid`: what the edge signs on an acting route for a PAT (kn-dev spec p5/01
    /// C13).
    pat: Option<(i64, Uuid)>,
    /// `rsrc`: the resource URI the edge checked a resource token against (kn-dev spec p8/07 C5).
    resource: Option<String>,
    /// `nid` and `aid`: the user's binding, else the root's default one (kn-dev spec p9/06).
    binding: Option<kn_service::assertion::Binding>,
}

impl<'a> Call<'a> {
    fn new(method: Method, target: &'a str, user: Option<Uuid>) -> Self {
        Self {
            method,
            target,
            user,
            amr: "oidc",
            headers: Vec::new(),
            body: None,
            cip: None,
            credential: None,
            pat: None,
            resource: None,
            binding: None,
        }
    }

    /// The call bound to `binding` (kn-dev spec p9/06).
    fn bound(mut self, binding: kn_service::assertion::Binding) -> Self {
        self.binding = Some(binding);
        self
    }

    /// An `oidc` call with an access token's `cexp` and `cjti` `jti` (kn-dev spec p5/01 C13).
    fn acting(method: Method, target: &'a str, user: Uuid, jti: &str) -> Self {
        let mut call = Self::new(method, target, Some(user));
        call.credential = Some((now() + 3600, jti.to_owned()));
        call
    }

    /// A `pat` call with the PAT's `cexp` and `cpid` (kn-dev spec p5/01 C13).
    fn with_pat(method: Method, target: &'a str, user: Uuid, id: Uuid) -> Self {
        let mut call = Self::new(method, target, Some(user));
        call.amr = "pat";
        call.pat = Some((now() + 3600, id));
        call
    }

    /// An `app` call (kn-dev spec p8/07 C5): with `resource`, a resource token's `cexp`, `cjti`
    /// and `rsrc`; without, a connected app's user token, which the edge signs no credential for.
    fn app(method: Method, target: &'a str, user: Uuid, jti: &str, resource: Option<String>) -> Self {
        let mut call = Self::new(method, target, Some(user));
        call.amr = "app";
        if resource.is_some() {
            call.credential = Some((now() + 3600, jti.to_owned()));
        }
        call.resource = resource;
        call
    }

    fn header(mut self, name: &'a str, value: &'a str) -> Self {
        self.headers.push((name, value));
        self
    }

    fn body(mut self, content_type: &'a str, body: impl Into<Vec<u8>>) -> Self {
        self.headers.push(("content-type", content_type));
        self.body = Some(body.into());
        self
    }

    fn stream(mut self) -> Self {
        self.credential = Some((now() + 3600, Uuid::now_v7().to_string()));
        self
    }
}

fn now() -> i64 {
    jiff::Timestamp::now().as_second()
}

/// A `caller` claim without its binding (`nid`, `aid`; kn-dev spec p9/06 R43).
fn without_binding(caller: &Value) -> Value {
    let mut caller = caller.clone();
    if let Some(object) = caller.as_object_mut() {
        object.remove("nid");
        object.remove("aid");
    }
    caller
}

/// The installed module and its fixture.
struct Proxy {
    f: Fixture,
    install: Uuid,
}

impl Proxy {
    /// [`MODULE`] `1.0.0` with `routes`, installed in tenant `b` and `active`.
    async fn with(pool: PgPoolOptions, connect: PgConnectOptions, settings: &[(&str, &str)], routes: Value) -> Self {
        let f = Fixture::new(pool, connect, settings).await;
        let stored = f.stored(&version("1.0.0", routes)).await;
        let (install, _) = f.install(&stored).await;
        let row = f.settled(install).await;
        assert_eq!(row.status, "active", "{row:?}");
        // The install closed the tenant's authorization bundle; a request sent before the rebuild
        // publishes it is answered `503 DATABASE_BUSY` (a replica converging), never served.
        assert!(
            f.h.running
                .authorization
                .settled(f.h.b.id, Duration::from_secs(30))
                .await,
            "the tenant's authorization bundle never became usable after the install"
        );
        Self { f, install }
    }

    async fn new(pool: PgPoolOptions, connect: PgConnectOptions) -> Self {
        Self::with(pool, connect, &[], routes()).await
    }

    fn admin(&self) -> Uuid {
        self.f.h.b.admin
    }

    fn path(&self, target: &str) -> String {
        format!("/{}/modules/{MODULE}{target}", self.f.h.b.slug)
    }

    fn assertion(&self, call: &Call<'_>, path: &str) -> String {
        let now = now();
        let mut claims = json!({
            "iss": kn_service::assertion::ISSUER, "aud": crate::AUDIENCE, "iat": now, "exp": now + 30,
            "tid": self.f.h.b.uuid(), "htm": call.method.as_str(), "htu": path,
        });
        let object = claims.as_object_mut().unwrap();
        if let Some(user) = call.user {
            object.insert("sub".into(), json!(user));
            object.insert("amr".into(), json!(call.amr));
        }
        if let Some(cip) = call.cip {
            object.insert("cip".into(), json!(cip));
        }
        if let Some((cexp, cjti)) = &call.credential {
            object.insert("cexp".into(), json!(cexp));
            object.insert("cjti".into(), json!(cjti));
        }
        if let Some((cexp, cpid)) = &call.pat {
            object.insert("cexp".into(), json!(cexp));
            object.insert("cpid".into(), json!(cpid));
        }
        if let Some(resource) = &call.resource {
            object.insert("rsrc".into(), json!(resource));
        }
        if let Some(binding) = call.binding {
            object.insert("nid".into(), json!(binding.node));
            object.insert("aid".into(), json!(binding.assignment));
        }
        self.f.h.running.sign_bound(&claims)
    }

    async fn send(&self, call: Call<'_>) -> reqwest::Response {
        self.send_to(MODULE, call).await
    }

    /// [`Self::send`] to the module `module` of tenant `b`.
    async fn send_to(&self, module: &str, call: Call<'_>) -> reqwest::Response {
        let path = format!("/{}/modules/{module}{}", self.f.h.b.slug, call.target);
        let assertion = self.assertion(&call, &path);
        let mut request = self
            .f
            .h
            .http
            .request(call.method.clone(), self.f.h.running.url(&path))
            .header(kn_service::assertion::HEADER, assertion);
        for (name, value) in &call.headers {
            request = request.header(*name, *value);
        }
        if let Some(body) = call.body {
            request = request.body(body);
        }
        request.send().await.unwrap()
    }

    /// The answer's status, error code and whole body.
    async fn refused(&self, call: Call<'_>) -> (StatusCode, String, Value) {
        let response = self.send(call).await;
        let status = response.status();
        let body: Value = serde_json::from_slice(&response.bytes().await.unwrap()).unwrap_or(Value::Null);
        (
            status,
            body["errors"][0]["code"].as_str().unwrap_or_default().to_owned(),
            body,
        )
    }

    /// The route calls the module received.
    fn calls(&self) -> Vec<Seen> {
        self.f
            .module
            .requests()
            .into_iter()
            .filter(|seen| seen.target().starts_with("/routes"))
            .collect()
    }

    /// Scripts every route call: `script` gets the request and the connection.
    fn script(&self, script: impl Fn(&Seen) -> Scripted + Send + Sync + 'static) {
        *self.f.module.script.lock().unwrap() = Some(Arc::new(move |seen: &Seen| {
            seen.target().starts_with("/routes").then(|| script(seen))
        }));
    }

    /// Every route call gets `raw`, then the connection closes.
    fn answers(&self, raw: impl Into<Vec<u8>>) {
        let raw: Vec<u8> = raw.into();
        self.script(move |_| respond(raw.clone()));
    }

    /// A `ws` handshake to `target` offering `protocols`.
    async fn socket(&self, target: &str, user: Uuid, cexp: i64, jti: &str, protocols: Option<&str>) -> SocketResult {
        let path = self.path(target);
        let mut call = Call::new(Method::GET, target, Some(user));
        call.credential = Some((cexp, jti.to_owned()));
        let assertion = self.assertion(&call, &path);
        let mut request = tungstenite::client::IntoClientRequest::into_client_request(format!(
            "ws://{}{path}",
            self.f.h.running.addr
        ))
        .unwrap();
        let headers = request.headers_mut();
        headers.insert(kn_service::assertion::HEADER, assertion.parse().unwrap());
        if let Some(protocols) = protocols {
            headers.insert("sec-websocket-protocol", protocols.parse().unwrap());
        }
        tokio_tungstenite::connect_async(request).await
    }

    async fn open_socket(&self, target: &str) -> Ws {
        let jti = Uuid::now_v7().to_string();
        self.socket(target, self.admin(), now() + 3600, &jti, None)
            .await
            .unwrap()
            .0
    }

    async fn revoke(&self, jti: &str) {
        let bucket = self.f.h.nats.jetstream().get_key_value("KN_REVOCATIONS").await.unwrap();
        let marker = kn_revocation::Marker {
            revoked_at_ms: kn_revocation::now_ms(),
            expires_at_ms: (now() + 3600) * 1000,
        };
        bucket
            .put(kn_revocation::jwt_key(jti), serde_json::to_vec(&marker).unwrap().into())
            .await
            .unwrap();
    }
}

type Ws = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<TcpStream>>;
type SocketResult = Result<(Ws, tungstenite::handshake::client::Response), tungstenite::Error>;

fn claims_of(seen: &Seen) -> Value {
    let assertion = seen.header("authorization").unwrap();
    let payload = assertion.strip_prefix("Bearer ").unwrap().split('.').nth(1).unwrap();
    serde_json::from_slice(&URL_SAFE_NO_PAD.decode(payload).unwrap()).unwrap()
}

fn http(status: u16, headers: &[(&str, &str)], body: &[u8]) -> Vec<u8> {
    let mut out = format!(
        "HTTP/1.1 {status} X\r\ncontent-length: {}\r\nconnection: close\r\n",
        body.len()
    );
    for (name, value) in headers {
        out.push_str(&format!("{name}: {value}\r\n"));
    }
    out.push_str("\r\n");
    let mut out = out.into_bytes();
    out.extend_from_slice(body);
    out
}

fn respond(raw: Vec<u8>) -> Scripted {
    Box::new(move |mut tls: ModuleStream| {
        Box::pin(async move {
            let _ = tls.write_all(&raw).await;
            let _ = tls.shutdown().await;
        })
    })
}

const SSE_HEAD: &[u8] = b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n";

/// An event stream: `first`, then one event per `every` (none when `None`), until the peer goes.
fn sse(first: &'static str, every: Option<Duration>) -> Scripted {
    Box::new(move |mut tls: ModuleStream| {
        Box::pin(async move {
            if tls.write_all(SSE_HEAD).await.is_err() || tls.write_all(first.as_bytes()).await.is_err() {
                return;
            }
            let _ = tls.flush().await;
            let mut n = 0;
            loop {
                match every {
                    Some(every) => tokio::time::sleep(every).await,
                    None => tokio::time::sleep(Duration::from_secs(3600)).await,
                }
                n += 1;
                if tls.write_all(format!("data: tick {n}\n\n").as_bytes()).await.is_err() {
                    return;
                }
                let _ = tls.flush().await;
            }
        })
    })
}

/// How a scripted module answers a socket handshake.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Shake {
    /// As RFC 6455 has it, picking the first offered subprotocol.
    Valid,
    /// A wrong `Sec-WebSocket-Accept`.
    BadAccept,
    /// A subprotocol nobody offered.
    Unoffered,
    /// An extension nobody offered.
    Extension,
}

/// A WebSocket module: the handshake of `shake`, then an echo. `close` closes with `4321`;
/// `big` answers 4096 bytes.
fn ws(seen: &Seen, shake: Shake) -> Scripted {
    let key = seen.header("sec-websocket-key").unwrap_or_default();
    let offered = seen.header("sec-websocket-protocol");
    Box::new(move |mut tls: ModuleStream| {
        Box::pin(async move {
            let accept = match shake {
                Shake::BadAccept => "AAAAAAAAAAAAAAAAAAAAAAAAAAA=".to_owned(),
                _ => tungstenite::handshake::derive_accept_key(key.as_bytes()),
            };
            let mut head = format!(
                "HTTP/1.1 101 Switching Protocols\r\nupgrade: websocket\r\nconnection: Upgrade\r\nsec-websocket-accept: {accept}\r\n"
            );
            match shake {
                Shake::Unoffered => head.push_str("sec-websocket-protocol: never.offered\r\n"),
                Shake::Extension => head.push_str("sec-websocket-extensions: permessage-deflate\r\n"),
                _ => {
                    if let Some(first) = offered.as_deref().and_then(|o| o.split(',').next()) {
                        head.push_str(&format!("sec-websocket-protocol: {}\r\n", first.trim()));
                    }
                }
            }
            head.push_str("\r\n");
            if tls.write_all(head.as_bytes()).await.is_err() {
                return;
            }
            let mut socket = tokio_tungstenite::WebSocketStream::from_raw_socket(tls, Role::Server, None).await;
            while let Some(Ok(message)) = socket.next().await {
                let answer = match message {
                    Message::Text(text) if text.as_str() == "close" => {
                        let frame = tungstenite::protocol::CloseFrame {
                            code: tungstenite::protocol::frame::coding::CloseCode::from(4321),
                            reason: "module says bye".into(),
                        };
                        let _ = futures::SinkExt::send(&mut socket, Message::Close(Some(frame))).await;
                        continue;
                    }
                    Message::Text(text) if text.as_str() == "big" => Message::Text("x".repeat(4096).into()),
                    Message::Text(text) => Message::Text(format!("echo:{}", text.as_str()).into()),
                    Message::Binary(bytes) => Message::Binary(bytes),
                    _ => continue,
                };
                if futures::SinkExt::send(&mut socket, answer).await.is_err() {
                    break;
                }
            }
        })
    })
}

/// A request written to core byte by byte: `head` (with its own headers), then `sent` of the body.
async fn raw(p: &Proxy, call: &Call<'_>, declared: usize, sent: &[u8]) -> TcpStream {
    let path = p.path(call.target);
    let assertion = p.assertion(call, &path);
    let mut stream = TcpStream::connect(p.f.h.running.addr).await.unwrap();
    let head = format!(
        "{} {path} HTTP/1.1\r\nhost: core\r\n{}: {assertion}\r\ncontent-type: application/octet-stream\r\ncontent-length: {declared}\r\n\r\n",
        call.method,
        kn_service::assertion::HEADER,
    );
    stream.write_all(head.as_bytes()).await.unwrap();
    stream.write_all(sent).await.unwrap();
    stream.flush().await.unwrap();
    stream
}

/// The status line's code and the whole answer read so far, once the head arrived.
async fn raw_answer(stream: &mut TcpStream, within: Duration) -> Option<(u16, String)> {
    let mut read = Vec::new();
    let mut buf = [0u8; 8192];
    let deadline = tokio::time::Instant::now() + within;
    loop {
        if read.windows(4).any(|w| w == b"\r\n\r\n") {
            // The error document follows the head at once.
            let _ = tokio::time::timeout(Duration::from_millis(200), stream.read(&mut buf))
                .await
                .map(|n| n.map(|n| read.extend_from_slice(&buf[..n])));
            let text = String::from_utf8_lossy(&read).into_owned();
            let code = text.split(' ').nth(1)?.parse().ok()?;
            return Some((code, text));
        }
        match tokio::time::timeout_at(deadline, stream.read(&mut buf)).await {
            Ok(Ok(n)) if n > 0 => read.extend_from_slice(&buf[..n]),
            _ => return None,
        }
    }
}

async fn close_code(ws: &mut Ws) -> (u16, String) {
    let deadline = tokio::time::Instant::now() + WAIT;
    loop {
        let frame = tokio::time::timeout_at(deadline, ws.next())
            .await
            .expect("a close within the wait");
        match frame {
            Some(Ok(Message::Close(Some(frame)))) => return (u16::from(frame.code), frame.reason.as_str().to_owned()),
            Some(Ok(Message::Close(None))) => return (1005, String::new()),
            Some(Ok(_)) => {}
            Some(Err(_)) | None => return (1006, String::new()),
        }
    }
}

async fn next_text(ws: &mut Ws) -> String {
    loop {
        match tokio::time::timeout(WAIT, ws.next()).await.expect("a message") {
            Some(Ok(Message::Text(text))) => return text.as_str().to_owned(),
            Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
            other => panic!("not a text message: {other:?}"),
        }
    }
}

/// Reads an open event stream until it ends; how long that took.
async fn ended(mut response: reqwest::Response) -> Duration {
    let started = Instant::now();
    let end = tokio::time::timeout(WAIT, async { while let Ok(Some(_)) = response.chunk().await {} }).await;
    assert!(end.is_ok(), "the stream never ended");
    started.elapsed()
}

/// An open event stream on `/events`, with its first event read.
async fn open_events(p: &Proxy, user: Uuid) -> (reqwest::Response, String) {
    let call = Call::new(Method::GET, "/events", Some(user)).stream();
    let jti = call.credential.clone().unwrap().1;
    let mut response = p.send(call).await;
    assert_eq!(response.status(), StatusCode::OK);
    let first = tokio::time::timeout(WAIT, response.chunk())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(&first[..], b"data: hello\n\n");
    (response, jti)
}

// --- C13 ---

pub(crate) async fn checks_run_in_order_before_any_call(pool: PgPoolOptions, connect: PgConnectOptions) {
    let p = Proxy::new(pool, connect).await;
    let admin = p.admin();
    let member =
        p.f.h
            .user(&p.f.h.b, "member@tenant-b.example.com", "Standard User")
            .await;
    let principal = p.f.row(p.install).await.unwrap().principal;
    let mut service = Call::new(Method::GET, "/plans", Some(principal));
    service.amr = "service";
    let cases = vec![
        // (1): the install's own principal is refused (kn-dev spec p6/02 C6).
        (service, StatusCode::FORBIDDEN, "FORBIDDEN"),
        (
            Call::new(Method::GET, "/orders/a%2Fb", Some(admin)),
            StatusCode::BAD_REQUEST,
            "INVALID_PATH",
        ),
        (
            Call::new(Method::GET, "/nothing", Some(admin)),
            StatusCode::NOT_FOUND,
            "NOT_FOUND",
        ),
        (
            Call::new(Method::DELETE, "/plans", Some(admin)),
            StatusCode::NOT_FOUND,
            "NOT_FOUND",
        ),
        // (4) before (5): an unknown route is `404` to a caller who holds nothing.
        (
            Call::new(Method::GET, "/nothing", Some(member)),
            StatusCode::NOT_FOUND,
            "NOT_FOUND",
        ),
        (
            Call::new(Method::GET, "/admin", Some(member)),
            StatusCode::FORBIDDEN,
            "FORBIDDEN",
        ),
        (
            Call::new(Method::GET, "/plans", None),
            StatusCode::UNAUTHORIZED,
            "UNAUTHORIZED",
        ),
        // (5) before (6): the permission before the body's encoding.
        (
            Call::new(Method::GET, "/admin", Some(member)).header("content-encoding", "gzip"),
            StatusCode::FORBIDDEN,
            "FORBIDDEN",
        ),
        (
            Call::new(Method::POST, "/orders/1", Some(admin))
                .header("content-encoding", "gzip")
                .body("application/json", "{}"),
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "CONTENT_ENCODING_UNSUPPORTED",
        ),
        (
            Call::new(Method::POST, "/orders/1", Some(admin)).body("application/json", vec![b'x'; 300_000]),
            StatusCode::PAYLOAD_TOO_LARGE,
            "PAYLOAD_TOO_LARGE",
        ),
    ];
    for (call, status, code) in cases {
        let target = call.target.to_owned();
        let (got, got_code, body) = p.refused(call).await;
        assert_eq!((got, got_code.as_str()), (status, code), "{target}: {body}");
    }
    // Another module's id, and a path that is no module's.
    let other = format!("/{}/modules/other-module/plans", p.f.h.b.slug);
    let (status, _) = p.f.h.call(Method::GET, &other, &p.f.h.b, Some(admin), None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert!(p.calls().is_empty(), "nothing is called before every check passes");
}

pub(crate) async fn caps_are_taken_before_the_read_and_the_body(pool: PgPoolOptions, connect: PgConnectOptions) {
    let settings = [("modules.routes.max-in-flight-per-tenant", "1")];
    let p = Proxy::with(pool, connect, &settings, routes()).await;
    // A slow upload holds the tenant's one slot: its body never arrives.
    let slow = Call::new(Method::POST, "/orders/1", Some(p.admin()));
    let mut held = raw(&p, &slow, 10, b"ab").await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let response = p.send(Call::new(Method::GET, "/plans", Some(p.admin()))).await;
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(response.headers()["retry-after"], "1");
    let body: Value = serde_json::from_slice(&response.bytes().await.unwrap()).unwrap();
    assert_eq!(body["errors"][0]["code"], "MODULE_BUSY", "{body}");
    assert!(p.calls().is_empty());
    // The slot is given back when the upload ends.
    held.write_all(b"cdefghij").await.unwrap();
    assert_eq!(raw_answer(&mut held, WAIT).await.unwrap().0, 200);
    let response = p.send(Call::new(Method::GET, "/plans", Some(p.admin()))).await;
    assert_eq!(response.status(), StatusCode::OK);
}

pub(crate) async fn a_declared_length_over_the_cap_is_413_before_reading(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let p = Proxy::new(pool, connect).await;
    // The route's cap is the default 262144; not one body byte is sent.
    let call = Call::new(Method::POST, "/orders/1", Some(p.admin()));
    let mut stream = raw(&p, &call, 262_145, b"").await;
    let (status, text) = raw_answer(&mut stream, Duration::from_secs(3)).await.unwrap();
    assert_eq!(status, 413, "{text}");
    assert!(text.contains("PAYLOAD_TOO_LARGE"), "{text}");
    assert!(p.calls().is_empty());
}

pub(crate) async fn buffered_bytes_past_the_budget_are_module_busy(pool: PgPoolOptions, connect: PgConnectOptions) {
    let settings = [("modules.routes.max-buffered-bytes", "4194304")];
    let big = json!([route(
        "upload",
        "/upload",
        &["POST"],
        json!({ "auth": "required", "permission": "API_ACCESS", "maxBodyBytes": 4_194_304 })
    )]);
    let p = Proxy::with(pool, connect, &settings, big).await;
    // One upload reserves its whole cap, which is the replica's budget.
    let call = Call::new(Method::POST, "/upload", Some(p.admin()));
    let _held = raw(&p, &call, 10, b"ab").await;
    // The held upload reserves at step 7, after the tenant read, the install and the caller; wait
    // for the reservation itself, not for a guess of how long that takes under load.
    p.f.h.running.wait_buffered(4_194_304).await;
    let (status, code, body) = p
        .refused(Call::new(Method::POST, "/upload", Some(p.admin())).body("text/plain", "x"))
        .await;
    assert_eq!(
        (status, code.as_str()),
        (StatusCode::SERVICE_UNAVAILABLE, "MODULE_BUSY"),
        "{body}"
    );
    assert!(p.calls().is_empty());
}

pub(crate) async fn a_slow_body_is_408(pool: PgPoolOptions, connect: PgConnectOptions) {
    let quick = json!([route(
        "upload",
        "/upload",
        &["POST"],
        json!({ "auth": "required", "permission": "API_ACCESS", "timeoutMs": 400 })
    )]);
    let p = Proxy::with(pool, connect, &[], quick).await;
    let call = Call::new(Method::POST, "/upload", Some(p.admin()));
    let mut stream = raw(&p, &call, 10, b"ab").await;
    let (status, text) = raw_answer(&mut stream, Duration::from_secs(5)).await.unwrap();
    assert_eq!(status, 408, "{text}");
    assert!(text.contains("REQUEST_TIMEOUT"), "{text}");
    assert!(p.calls().is_empty());
}

pub(crate) async fn a_service_principal_is_refused(pool: PgPoolOptions, connect: PgConnectOptions) {
    let p = Proxy::new(pool, connect).await;
    let principal = p.f.row(p.install).await.unwrap().principal;
    for (target, method) in [("/plans", Method::GET), ("/webhooks/stripe", Method::POST)] {
        // The install's own principal, with a token of its own, on a required and a public route.
        let mut call = Call::new(method, target, Some(principal));
        call.amr = "service";
        let (status, code, body) = p.refused(call).await;
        assert_eq!((status, code.as_str()), (StatusCode::FORBIDDEN, "FORBIDDEN"), "{body}");
    }
    assert!(p.calls().is_empty());
}

/// Kn-dev spec p6/02 C6: a connected app's principal (`amr` `service`, not an install's) is not
/// refused at (1): it is checked like any caller, `API_ACCESS` and the route's permission from
/// the app's grants.
pub(crate) async fn an_app_principal_is_checked_for_the_permission(pool: PgPoolOptions, connect: PgConnectOptions) {
    let p = Proxy::new(pool, connect).await;
    let h = &p.f.h;
    let app = json!({
        "name": "poller",
        "clientType": "confidential",
        "grantTypes": ["client_credentials"],
        "scopes": ["api"],
        "permissions": {"system": []},
    });
    let (status, body) = h.post(&h.b, p.admin(), "connected-apps", app).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let principal: Uuid = body["data"]["attributes"]["principalId"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    // `/plans` needs `API_ACCESS`, which every app principal holds.
    let mut allowed = Call::new(Method::GET, "/plans", Some(principal));
    allowed.amr = "service";
    assert_eq!(p.send(allowed).await.status(), StatusCode::OK);
    // `/admin` needs `MANAGE_USERS`, which this app was not given.
    let mut refused = Call::new(Method::GET, "/admin", Some(principal));
    refused.amr = "service";
    let (status, code, body) = p.refused(refused).await;
    assert_eq!((status, code.as_str()), (StatusCode::FORBIDDEN, "FORBIDDEN"), "{body}");
    assert_eq!(p.calls().len(), 1, "only the permitted call reached the module");
}

pub(crate) async fn a_disable_committed_after_the_edge_matched_is_404(pool: PgPoolOptions, connect: PgConnectOptions) {
    let p = Proxy::new(pool, connect).await;
    assert_eq!(
        p.send(Call::new(Method::GET, "/plans", Some(p.admin()))).await.status(),
        StatusCode::OK
    );
    let (status, body) = p.f.patch_enabled(p.install, false, false).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    // The edge's document may still hold the route: core reads the install at the call.
    let before = p.calls().len();
    for call in [
        Call::new(Method::GET, "/plans", Some(p.admin())),
        Call::new(Method::POST, "/webhooks/stripe", None).body("application/json", "{}"),
    ] {
        let (status, code, body) = p.refused(call).await;
        assert_eq!((status, code.as_str()), (StatusCode::NOT_FOUND, "NOT_FOUND"), "{body}");
    }
    assert_eq!(p.calls().len(), before);
    let (status, body) = p.f.patch_enabled(p.install, true, false).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    p.f.settled(p.install).await;
    assert_eq!(
        p.send(Call::new(Method::GET, "/plans", Some(p.admin()))).await.status(),
        StatusCode::OK
    );
}

pub(crate) async fn api_access_and_the_permission_are_checked_again(pool: PgPoolOptions, connect: PgConnectOptions) {
    let p = Proxy::new(pool, connect).await;
    let h = &p.f.h;
    let member = h.user(&h.b, "member@tenant-b.example.com", "Standard User").await;
    let reader = h.user(&h.b, "reader@tenant-b.example.com", "Read Only").await;
    // A member holds `API_ACCESS`, not `MANAGE_USERS`.
    assert_eq!(
        p.send(Call::new(Method::GET, "/plans", Some(member))).await.status(),
        StatusCode::OK
    );
    let (status, code, _) = p.refused(Call::new(Method::GET, "/admin", Some(member))).await;
    assert_eq!((status, code.as_str()), (StatusCode::FORBIDDEN, "FORBIDDEN"));
    assert_eq!(
        p.send(Call::new(Method::GET, "/admin", Some(p.admin()))).await.status(),
        StatusCode::OK
    );
    // No `API_ACCESS`: refused whatever the route asks.
    let (status, code, _) = p.refused(Call::new(Method::GET, "/plans", Some(reader))).await;
    assert_eq!((status, code.as_str()), (StatusCode::FORBIDDEN, "FORBIDDEN"));
    // A user who is no longer `ACTIVE` is `401`, as on every route.
    h.write_user(&h.b, &PLATFORM, Some(member), json!({"status": "INACTIVE"}))
        .await
        .unwrap();
    let (status, _, _) = p.refused(Call::new(Method::GET, "/plans", Some(member))).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(p.calls().len(), 2, "only the two admitted calls reached the module");
}

pub(crate) async fn encoded_slashes_are_400(pool: PgPoolOptions, connect: PgConnectOptions) {
    let p = Proxy::new(pool, connect).await;
    for target in ["/orders/a%2Fb", "/orders/a%2fb", "/orders/a%5Cb", "/orders/a%5cb"] {
        let (status, code, body) = p.refused(Call::new(Method::GET, target, Some(p.admin()))).await;
        assert_eq!(
            (status, code.as_str()),
            (StatusCode::BAD_REQUEST, "INVALID_PATH"),
            "{target}: {body}"
        );
    }
    // Any other escape passes as it came.
    let response = p
        .send(Call::new(Method::GET, "/orders/a%20b%25", Some(p.admin())))
        .await;
    assert_eq!(response.status(), StatusCode::OK);
    let [seen] = p.calls().try_into().unwrap();
    assert_eq!(seen.target(), "/routes/orders/a%20b%25");
}

/// C13 (8), slice p4/04 C27–C29: a module `5xx` counts for the install's breaker, a `4xx` does
/// not, and an open breaker refuses a route call before any call.
pub(crate) async fn an_open_breaker_refuses_before_any_call(pool: PgPoolOptions, connect: PgConnectOptions) {
    let settings = [
        ("modules.breaker.failure-threshold", "2"),
        ("modules.breaker.open-seconds", "300"),
    ];
    let p = Proxy::with(pool, connect, &settings, routes()).await;
    // A caller's `4xx`, however often, opens nothing.
    p.answers(http(422, &[("content-type", "application/json")], b"{}"));
    for _ in 0..3 {
        let response = p.send(Call::new(Method::GET, "/plans", Some(p.admin()))).await;
        assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
    }
    // Two module failures do.
    p.answers(http(500, &[("content-type", "application/json")], b"{}"));
    for _ in 0..2 {
        let (status, code, _) = p.refused(Call::new(Method::GET, "/plans", Some(p.admin()))).await;
        assert_eq!((status, code.as_str()), (StatusCode::BAD_GATEWAY, "MODULE_ERROR"));
    }
    let before = p.calls().len();
    assert_eq!(before, 5);
    for call in [
        Call::new(Method::GET, "/plans", Some(p.admin())),
        Call::new(Method::POST, "/webhooks/stripe", None).body("application/json", "{}"),
    ] {
        let response = p.send(call).await;
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert!(response.headers().get("retry-after").is_some());
        let body: Value = serde_json::from_slice(&response.bytes().await.unwrap()).unwrap();
        assert_eq!(body["errors"][0]["code"], "MODULE_UNAVAILABLE", "{body}");
    }
    assert_eq!(p.calls().len(), before, "an open breaker calls nothing");
}

// --- C14 ---

pub(crate) async fn url_is_the_base_routes_rest_and_raw_query(pool: PgPoolOptions, connect: PgConnectOptions) {
    let p = Proxy::new(pool, connect).await;
    let target = "/orders/2026/a%20b?b=2&a=1&a=%2B&flag";
    assert_eq!(
        p.send(Call::new(Method::GET, target, Some(p.admin()))).await.status(),
        StatusCode::OK
    );
    let [seen] = p.calls().try_into().unwrap();
    assert_eq!(seen.target(), format!("/routes{target}"));
    assert!(seen.head.starts_with("GET "), "{}", seen.head);
    let claims = claims_of(&seen);
    assert_eq!(claims["htu"], format!("{}/routes{target}", p.f.base_url()));
    assert_eq!(claims["htm"], "GET");
    assert_eq!(claims["aud"], p.f.base_url());
    assert_eq!(seen.header("accept-encoding").as_deref(), Some("identity"));
}

pub(crate) async fn binary_body_is_sent_byte_for_byte(pool: PgPoolOptions, connect: PgConnectOptions) {
    let p = Proxy::new(pool, connect).await;
    let body: Vec<u8> = (0..=255u8).chain([0xff, 0xfe, 0x00, 0xc3, 0x28]).collect();
    let call = Call::new(Method::POST, "/orders/1", Some(p.admin()))
        .body("application/octet-stream", body.clone())
        .header("idempotency-key", "k-1");
    assert_eq!(p.send(call).await.status(), StatusCode::OK);
    let [seen] = p.calls().try_into().unwrap();
    assert_eq!(seen.body, body);
    let claims = claims_of(&seen);
    assert_eq!(claims["body_sha256"], kn_jose::sha256_b64url(&body));
    assert_eq!(claims["hct"], "application/octet-stream");
    assert_eq!(claims["idk"], "k-1");
    assert_eq!(seen.header("idempotency-key").as_deref(), Some("k-1"));
    assert_eq!(seen.header("content-type").as_deref(), Some("application/octet-stream"));
}

pub(crate) async fn required_routes_forward_only_the_allowlist(pool: PgPoolOptions, connect: PgConnectOptions) {
    let p = Proxy::new(pool, connect).await;
    let call = Call::new(Method::POST, "/orders/1", Some(p.admin()))
        .body("application/json", "{}")
        .header("accept", "text/csv")
        .header("accept-language", "nl")
        .header("if-match", "\"3\"")
        .header("idempotency-key", "k-2")
        .header("last-event-id", "41")
        .header("x-custom", "header-canary")
        .header("user-agent", "browser-canary")
        .header("origin", "https://app.example.test")
        .header("referer", "https://app.example.test/page")
        .header("x-forwarded-for", "203.0.113.9")
        .header("kn-access-token", "forged-token-canary");
    assert_eq!(p.send(call).await.status(), StatusCode::OK);
    let [seen] = p.calls().try_into().unwrap();
    let mut names = seen.names();
    names.sort_unstable();
    names.retain(|name| name != "host" && name != "content-length");
    assert_eq!(
        names,
        [
            "accept",
            "accept-encoding",
            "accept-language",
            "authorization",
            "content-type",
            "idempotency-key",
            "if-match",
            "kn-access-token",
            "last-event-id",
        ]
    );
    assert_eq!(seen.header("kn-access-token").as_deref(), Some(TOKEN_CANARY));
    assert_eq!(seen.header("accept").as_deref(), Some("text/csv"));
    assert_eq!(seen.header("last-event-id").as_deref(), Some("41"));
}

pub(crate) async fn public_routes_forward_all_but_the_denylist(pool: PgPoolOptions, connect: PgConnectOptions) {
    let p = Proxy::new(pool, connect).await;
    let body = br#"{"id":"evt_1"}"#;
    let call = Call::new(Method::POST, "/webhooks/stripe", None)
        .body("application/json", body.to_vec())
        .header("stripe-signature", "t=1,v1=abc")
        .header("webhook-id", "msg_1")
        .header("svix-signature", "v1,xyz")
        .header("user-agent", "Provider/1.0")
        .header("x-custom", "kept")
        .header("authorization", "Bearer caller-canary")
        .header("cookie", "session=cookie-canary")
        .header("x-forwarded-for", "203.0.113.9")
        .header("x-real-ip", "203.0.113.9")
        .header("x-request-id", "req-canary")
        .header("kn-access-token", "forged-token-canary")
        .header("traceparent", "00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01")
        .header("range", "bytes=0-1")
        .header("if-none-match", "\"1\"");
    assert_eq!(p.send(call).await.status(), StatusCode::OK);
    let [seen] = p.calls().try_into().unwrap();
    assert_eq!(seen.body, body);
    let names = seen.names();
    for kept in [
        "stripe-signature",
        "webhook-id",
        "svix-signature",
        "user-agent",
        "x-custom",
        "content-type",
    ] {
        assert!(names.contains(&kept.to_owned()), "{kept} dropped: {names:?}");
    }
    for dropped in [
        "cookie",
        "x-forwarded-for",
        "x-real-ip",
        "x-request-id",
        "range",
        "if-none-match",
        "traceparent",
    ] {
        assert!(!names.contains(&dropped.to_owned()), "{dropped} forwarded: {names:?}");
    }
    // The module's own credentials, never the caller's.
    assert!(seen.header("authorization").unwrap().starts_with("Bearer ey"));
    assert_eq!(seen.header("kn-access-token").as_deref(), Some(TOKEN_CANARY));
    assert!(
        !seen.head.contains("canary") || seen.head.matches("canary").count() == 1,
        "{}",
        seen.head
    );
    assert_eq!(seen.header("stripe-signature").as_deref(), Some("t=1,v1=abc"));
}

pub(crate) async fn route_claim_url_and_client_only_on_public_routes(pool: PgPoolOptions, connect: PgConnectOptions) {
    let p = Proxy::new(pool, connect).await;
    let mut hook = Call::new(Method::POST, "/webhooks/stripe?x=1", None).body("application/json", "{}");
    hook.cip = Some("203.0.113.77");
    assert_eq!(p.send(hook).await.status(), StatusCode::OK);
    let mut plans = Call::new(Method::GET, "/plans?page=2", Some(p.admin()));
    plans.cip = Some("203.0.113.78");
    assert_eq!(p.send(plans).await.status(), StatusCode::OK);
    let [hook, plans] = p.calls().try_into().unwrap();
    let base = super::super::module_calls::PUBLIC_BASE;
    let slug = &p.f.h.b.slug;
    // Kn-dev spec p5/14 C18: every route claim carries the call's absolute deadline (Unix ms),
    // checked here as a later instant; `module_routes::tests::assertion_carries_route_deadline`
    // checks its value.
    let route_of = |seen: &Seen| {
        let mut route = claims_of(seen)["route"].clone();
        let deadline = route
            .as_object_mut()
            .and_then(|r| r.remove("deadline"))
            .and_then(|d| d.as_i64())
            .expect("route.deadline");
        assert!(
            deadline > jiff::Timestamp::now().as_millisecond() - 60_000,
            "{deadline}"
        );
        route
    };
    assert_eq!(
        route_of(&hook),
        json!({
            "key": "hook",
            "url": format!("{base}/{slug}/modules/{MODULE}/webhooks/stripe?x=1"),
            "client": "203.0.113.77",
            // Kn-dev spec p4/12 C33: the shell base, here the public base (no `platform.ui-base-url`).
            "ui": format!("{base}/{slug}"),
        })
    );
    assert_eq!(
        route_of(&plans),
        json!({
            "key": "plans",
            "url": format!("{base}/{slug}/modules/{MODULE}/plans?page=2"),
            "ui": format!("{base}/{slug}"),
        })
    );
}

pub(crate) async fn caller_only_on_required_routes(pool: PgPoolOptions, connect: PgConnectOptions) {
    let p = Proxy::new(pool, connect).await;
    assert_eq!(
        p.send(Call::new(Method::GET, "/plans", Some(p.admin()))).await.status(),
        StatusCode::OK
    );
    let hook = Call::new(Method::POST, "/webhooks/stripe", None).body("application/json", "{}");
    assert_eq!(p.send(hook).await.status(), StatusCode::OK);
    let [plans, hook] = p.calls().try_into().unwrap();
    // Kn-dev spec p9/06 R43: the caller claim names the request's binding, here the root.
    let binding = kn_service::assertion::testing::default_binding(p.f.h.b.uuid(), p.admin());
    assert_eq!(
        claims_of(&plans)["caller"],
        json!({ "sub": p.admin(), "user_type": "INTERNAL",
                "nid": binding.node, "aid": binding.assignment })
    );
    assert!(claims_of(&hook).get("caller").is_none());
    assert_eq!(claims_of(&plans)["sub"], p.install.to_string());
}

/// Kn-dev spec p9/06 R43, R45: a route call's caller claim names the request's binding (`nid`,
/// `aid`); bound below the root, a route of a module with no tree entry and no `tree` of its
/// own is `403 ORG_NODE_NOT_ENFORCED` before any call.
pub(crate) async fn caller_claim_names_the_binding(pool: PgPoolOptions, connect: PgConnectOptions) {
    let p = Proxy::new(pool, connect).await;
    let tenant = p.f.h.b.uuid();
    let mut admin = p.f.h.tdb.admin().await;
    let (root_assignment, profile): (Uuid, Uuid) = sqlx::query_as(
        "SELECT id, profile_id FROM org_assignment WHERE tenant_id = $1 AND user_id = $2 AND org_node_id = $1",
    )
    .bind(tenant)
    .bind(p.admin())
    .fetch_one(&mut admin)
    .await
    .unwrap();
    drop(admin);
    let at_root = kn_service::assertion::Binding {
        node: tenant,
        assignment: root_assignment,
    };
    let call = Call::new(Method::GET, "/plans", Some(p.admin())).bound(at_root);
    assert_eq!(p.send(call).await.status(), StatusCode::OK);
    let [plans] = p.calls().try_into().unwrap();
    let caller = &claims_of(&plans)["caller"];
    assert_eq!(caller["nid"], json!(tenant), "{caller}");
    assert_eq!(caller["aid"], json!(root_assignment), "{caller}");

    let x = p.f.h.region_node(&p.f.h.b, "X").await;
    let (status, body) = p.f.h.assign(&p.f.h.b, p.admin(), p.admin(), x, profile).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let assignment = crate::testing::parse_any(body["data"]["id"].as_str().unwrap()).unwrap();
    let below = kn_service::assertion::Binding { node: x, assignment };
    let (status, code, body) = p
        .refused(Call::new(Method::GET, "/plans", Some(p.admin())).bound(below))
        .await;
    assert_eq!(
        (status, code.as_str()),
        (StatusCode::FORBIDDEN, "ORG_NODE_NOT_ENFORCED"),
        "{body}"
    );
    assert!(p.calls().len() == 1, "no call below the root");
}

// --- Kn-dev spec p8/05 C9, p8/06 R7: delegated callers on a module route ---

/// A module with a `delegatedCallers` route (`GET`, `POST`), one whose permission is
/// `MANAGE_USERS`, and a plain route.
fn delegated_routes() -> Value {
    let delegated =
        |permission: &str| json!({ "auth": "required", "permission": permission, "delegatedCallers": true });
    json!([
        route("files", "/files/**", &["GET", "POST"], delegated("API_ACCESS")),
        route("users", "/users", &["GET"], delegated("MANAGE_USERS")),
        route("plans", "/plans", &["GET"], required("API_ACCESS")),
    ])
}

/// An install that may act for its callers with `delegated` and holds nothing of its own.
fn agent<'a>(id: &'a str, delegated: Value) -> Version<'a> {
    Version {
        id,
        version: "1.0.0",
        files: vec![],
        permissions: json!({ "system": [], "objects": [], "delegated": delegated }),
    }
}

impl Proxy {
    /// [`Self::with`] [`delegated_routes`], and an agent install whose stored delegated grants
    /// consent to `routes` of [`MODULE`]: the agent's principal.
    async fn delegating(pool: PgPoolOptions, connect: PgConnectOptions, routes: &[&str]) -> (Self, Uuid) {
        let p = Self::with(pool, connect, &[], delegated_routes()).await;
        let (_, via) =
            p.f.acting_install(&agent(
                "acc-agent",
                json!({ "moduleRoutes": [{ "module": MODULE, "routes": routes }] }),
            ))
            .await;
        (p, via)
    }
}

/// C9: a delegated `GET` of a consented `delegatedCallers` route reaches the module with the
/// caller and the acting install in the signed `caller.via`, and the module's own token: the
/// delegated token is never forwarded, and none is minted.
pub(crate) async fn delegated_get_on_delegated_callers_carries_via_not_the_token(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let (p, via) = Proxy::delegating(pool, connect, &["files"]).await;
    let (status, body) =
        p.f.delegated(p.admin(), via, Method::GET, &p.path("/files/a?x=1"), None)
            .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let [seen] = p.calls().try_into().unwrap();
    assert_eq!(
        seen.header("kn-access-token").as_deref(),
        Some(TOKEN_CANARY),
        "the module's own token"
    );
    let claims = claims_of(&seen);
    assert_eq!(
        without_binding(&claims["caller"]),
        json!({ "sub": p.admin(), "user_type": "INTERNAL", "via": { "type": "module", "userId": via } }),
        "{claims}"
    );
    assert_eq!(claims["caller"]["nid"], json!(p.f.h.b.uuid()), "{claims}");
    assert!(claims["route"].get("actsFor").is_none(), "{claims}");
    assert!(p.delegations().is_empty(), "no delegated token is minted");
    // The caller's own call carries no `via`.
    assert_eq!(
        p.send(Call::new(Method::GET, "/files/a", Some(p.admin())))
            .await
            .status(),
        StatusCode::OK
    );
    assert!(claims_of(&p.calls().pop().unwrap())["caller"].get("via").is_none());
}

/// C9: a delegated request reaches only the `GET` of a consented `delegatedCallers` route whose
/// permission both sides hold: a `POST` of it, a route without `delegatedCallers`, one whose
/// permission the install's delegated grants lack, and a missing route are each `403`, and
/// nothing is called.
pub(crate) async fn delegated_post_on_delegated_callers_is_403(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (p, via) = Proxy::delegating(pool, connect, &["files", "users", "plans"]).await;
    let admin = p.admin();
    let body = Some(json!({}));
    let (status, answer) = p.f.delegated(admin, via, Method::POST, &p.path("/files/a"), body).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "a delegated POST: {answer}");
    for target in ["/plans", "/users", "/missing"] {
        let (status, answer) = p.f.delegated(admin, via, Method::GET, &p.path(target), None).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{target}: {answer}");
    }
    let (status, answer) =
        p.f.delegated(
            admin,
            via,
            Method::GET,
            &format!("/{}/modules/acc-none/x", p.f.h.b.slug),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "a module no tenant installs: {answer}");
    assert!(p.calls().is_empty(), "nothing reached the module");
}

/// C9: an install whose delegated grants do not name the route, an `act` that is no install's
/// principal, and a disabled install are each `403`.
pub(crate) async fn delegated_without_consent_is_403(pool: PgPoolOptions, connect: PgConnectOptions) {
    let p = Proxy::with(pool, connect, &[], delegated_routes()).await;
    let admin = p.admin();
    let consent = json!({ "moduleRoutes": [{ "module": MODULE, "routes": ["files"] }] });
    let (install, via) = p.f.acting_install(&agent("acc-agent", consent)).await;
    let (_, other) =
        p.f.acting_install(&agent("acc-other", json!({ "system": ["VIEW_SETUP"] })))
            .await;
    let files = p.path("/files/a");
    let (status, answer) = p.f.delegated(admin, via, Method::GET, &files, None).await;
    assert_eq!(status, StatusCode::OK, "the consenting install reads: {answer}");
    let (status, answer) = p.f.delegated(admin, other, Method::GET, &files, None).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "no moduleRoutes: {answer}");
    let (status, answer) = p.f.delegated(admin, Uuid::now_v7(), Method::GET, &files, None).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "no install: {answer}");
    let (status, answer) = p.f.patch_enabled(install, false, false).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    let (status, answer) = p.f.delegated(admin, via, Method::GET, &files, None).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "a disabled install: {answer}");
    assert_eq!(p.calls().len(), 1);
}

pub(crate) async fn no_token_on_ws(pool: PgPoolOptions, connect: PgConnectOptions) {
    let p = Proxy::new(pool, connect).await;
    p.script(|seen| ws(seen, Shake::Valid));
    let mut socket = p.open_socket("/live").await;
    futures::SinkExt::send(&mut socket, Message::Text("hi".into()))
        .await
        .unwrap();
    assert_eq!(next_text(&mut socket).await, "echo:hi");
    let [seen] = p.calls().try_into().unwrap();
    assert!(seen.header("kn-access-token").is_none(), "{:?}", seen.names());
    assert!(claims_of(&seen).get("ath").is_none());
}

// --- C16 ---

pub(crate) async fn content_length_over_the_cap_is_502(pool: PgPoolOptions, connect: PgConnectOptions) {
    let settings = [("modules.routes.max-response-bytes", "1024")];
    let p = Proxy::with(pool, connect, &settings, routes()).await;
    p.answers(http(200, &[("content-type", "application/json")], &vec![b'x'; 1025]));
    let (status, code, body) = p.refused(Call::new(Method::GET, "/plans", Some(p.admin()))).await;
    assert_eq!(
        (status, code.as_str()),
        (StatusCode::BAD_GATEWAY, "MODULE_RESPONSE_INVALID"),
        "{body}"
    );
    assert_eq!(body["errors"][0]["meta"]["reason"], "TOO_LARGE");
    // Kn-dev spec p4/16: the refusal names the cap it passed.
    assert_eq!(body["errors"][0]["meta"]["limit"], 1024);
    // At the cap it passes.
    p.answers(http(200, &[("content-type", "application/json")], &vec![b'x'; 1024]));
    let response = p.send(Call::new(Method::GET, "/plans", Some(p.admin()))).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.bytes().await.unwrap().len(), 1024);
}

/// An empty answer, typed or not, is relayed empty: the source that ended before the head is
/// never polled again (gate run 43640217369's panic).
pub(crate) async fn an_empty_answer_is_relayed_empty(pool: PgPoolOptions, connect: PgConnectOptions) {
    let p = Proxy::new(pool, connect).await;
    for (status, headers) in [
        (200, vec![("content-type", "application/json")]),
        (200, vec![]),
        (204, vec![]),
    ] {
        p.answers(http(status, &headers, b""));
        let response = p.send(Call::new(Method::GET, "/plans", Some(p.admin()))).await;
        assert_eq!(response.status().as_u16(), status, "{headers:?}");
        assert!(response.bytes().await.unwrap().is_empty(), "{headers:?}");
    }
    // The process still answers: no task panicked holding the call's caps.
    p.answers(http(200, &[("content-type", "application/json")], b"{}"));
    let response = p.send(Call::new(Method::GET, "/plans", Some(p.admin()))).await;
    assert_eq!(response.status(), StatusCode::OK);
}

pub(crate) async fn a_body_over_the_cap_is_cut(pool: PgPoolOptions, connect: PgConnectOptions) {
    let settings = [("modules.routes.max-response-bytes", "1024")];
    let p = Proxy::with(pool, connect, &settings, routes()).await;
    // No declared length: 512 bytes, then far more.
    p.script(|_| {
        Box::new(|mut tls: ModuleStream| {
            Box::pin(async move {
                let head = b"HTTP/1.1 200 OK\r\ncontent-type: application/octet-stream\r\nconnection: close\r\n\r\n";
                let _ = tls.write_all(head).await;
                let _ = tls.write_all(&[b'a'; 512]).await;
                let _ = tls.flush().await;
                tokio::time::sleep(Duration::from_millis(300)).await;
                let _ = tls.write_all(&[b'b'; 4096]).await;
                let _ = tls.shutdown().await;
            })
        })
    });
    let mut response = p.send(Call::new(Method::GET, "/plans", Some(p.admin()))).await;
    assert_eq!(response.status(), StatusCode::OK);
    let mut read = 0;
    let cut = loop {
        match response.chunk().await {
            Ok(Some(chunk)) => read += chunk.len(),
            Ok(None) => break false,
            Err(_) => break true,
        }
    };
    assert!(cut, "the response completed after {read} bytes");
    assert!(read <= 1024, "{read}");
}

// --- kn-dev spec p4/16: `responseMode: stream` ---

/// One `responseMode: stream` download route.
fn download_routes() -> Value {
    json!([route(
        "download",
        "/download",
        &["GET"],
        json!({ "auth": "required", "permission": "API_ACCESS", "responseMode": "stream" })
    )])
}

/// A download's head: `200`, `application/octet-stream`, `length` when given.
fn download_head(length: Option<u64>) -> Vec<u8> {
    let length = length.map(|n| format!("content-length: {n}\r\n")).unwrap_or_default();
    format!("HTTP/1.1 200 OK\r\ncontent-type: application/octet-stream\r\n{length}connection: close\r\n\r\n")
        .into_bytes()
}

/// Reads `response` to its end: the bytes read and whether the transfer failed (aborted) rather
/// than completed.
async fn read_out(response: &mut reqwest::Response) -> (usize, bool) {
    let mut read = 0;
    loop {
        match response.chunk().await {
            Ok(Some(chunk)) => read += chunk.len(),
            Ok(None) => return (read, false),
            Err(_) => return (read, true),
        }
    }
}

/// A download passes through unbuffered: a body far over `modules.routes.max-response-bytes`
/// reaches the caller whole, with its `Content-Length`, and its first half reaches the caller
/// before the module sends the second (the module waits for the caller to have it).
pub(crate) async fn a_stream_passes_bytes_unbuffered(pool: PgPoolOptions, connect: PgConnectOptions) {
    const HALF: usize = 100_000;
    let settings = [("modules.routes.max-response-bytes", "1024")];
    let p = Proxy::with(pool, connect, &settings, download_routes()).await;
    let half_read = Arc::new(tokio::sync::Notify::new());
    let module_waits = half_read.clone();
    p.script(move |_| {
        let half_read = module_waits.clone();
        Box::new(move |mut tls: ModuleStream| {
            Box::pin(async move {
                let _ = tls.write_all(&download_head(Some(2 * HALF as u64))).await;
                let _ = tls.write_all(&[b'a'; HALF]).await;
                let _ = tls.flush().await;
                half_read.notified().await;
                let _ = tls.write_all(&[b'b'; HALF]).await;
                let _ = tls.shutdown().await;
            })
        })
    });
    let mut response = p.send(Call::new(Method::GET, "/download", Some(p.admin()))).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.content_length(), Some(2 * HALF as u64));
    assert_eq!(response.headers()["content-type"], "application/octet-stream");
    let mut body = Vec::new();
    let mut told = false;
    let whole = tokio::time::timeout(WAIT, async {
        while let Some(chunk) = response.chunk().await.unwrap() {
            body.extend_from_slice(&chunk);
            if !told && body.len() >= HALF {
                told = true;
                half_read.notify_one();
            }
        }
    })
    .await;
    assert!(
        whole.is_ok(),
        "the first half never reached the caller: {} bytes",
        body.len()
    );
    assert_eq!(body.len(), 2 * HALF);
    assert!(body[..HALF].iter().all(|b| *b == b'a') && body[HALF..].iter().all(|b| *b == b'b'));
}

/// A download's `2xx` without a `Content-Length` is `502 MODULE_RESPONSE_INVALID`
/// `CONTENT_LENGTH`, and one over `modules.routes.max-stream-bytes` is `TOO_LARGE` with
/// `meta.limit`: an error document, before any of the module's bytes.
pub(crate) async fn a_stream_needs_a_content_length_within_the_cap(pool: PgPoolOptions, connect: PgConnectOptions) {
    let settings = [("modules.routes.max-stream-bytes", "1048576")];
    let p = Proxy::with(pool, connect, &settings, download_routes()).await;
    let mut raw = download_head(None);
    raw.extend_from_slice(&[b'a'; 4096]);
    p.answers(raw);
    let (status, code, body) = p.refused(Call::new(Method::GET, "/download", Some(p.admin()))).await;
    assert_eq!(
        (status, code.as_str()),
        (StatusCode::BAD_GATEWAY, "MODULE_RESPONSE_INVALID"),
        "{body}"
    );
    assert_eq!(body["errors"][0]["meta"]["reason"], "CONTENT_LENGTH", "{body}");

    let mut raw = download_head(Some(1_048_577));
    raw.extend_from_slice(&[b'a'; 4096]);
    p.answers(raw);
    let (status, code, body) = p.refused(Call::new(Method::GET, "/download", Some(p.admin()))).await;
    assert_eq!(
        (status, code.as_str()),
        (StatusCode::BAD_GATEWAY, "MODULE_RESPONSE_INVALID"),
        "{body}"
    );
    assert_eq!(body["errors"][0]["meta"]["reason"], "TOO_LARGE", "{body}");
    assert_eq!(body["errors"][0]["meta"]["limit"], 1_048_576, "{body}");

    // At the cap it passes.
    let mut raw = download_head(Some(1_048_576));
    raw.extend_from_slice(&vec![b'a'; 1_048_576]);
    p.answers(raw);
    let mut response = p.send(Call::new(Method::GET, "/download", Some(p.admin()))).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(read_out(&mut response).await, (1_048_576, false));
}

/// A download that ends short of its `Content-Length`, or goes quiet past
/// `modules.routes.stream-idle-timeout-ms`, is aborted after its status line: the caller's
/// transfer fails, never completes short.
pub(crate) async fn a_stream_aborts_when_short_or_idle(pool: PgPoolOptions, connect: PgConnectOptions) {
    let settings = [("modules.routes.stream-idle-timeout-ms", "1000")];
    let p = Proxy::with(pool, connect, &settings, download_routes()).await;
    // Short: 500 of 1000 bytes, then the module closes.
    let mut raw = download_head(Some(1000));
    raw.extend_from_slice(&[b'a'; 500]);
    p.answers(raw);
    let mut response = p.send(Call::new(Method::GET, "/download", Some(p.admin()))).await;
    assert_eq!(response.status(), StatusCode::OK);
    let (read, aborted) = read_out(&mut response).await;
    assert!(aborted, "a short download completed after {read} bytes");
    assert!(read <= 500, "{read}");

    // Idle: 100 of 1000 bytes, then silence past the idle timeout.
    p.script(|_| {
        Box::new(|mut tls: ModuleStream| {
            Box::pin(async move {
                let _ = tls.write_all(&download_head(Some(1000))).await;
                let _ = tls.write_all(&[b'a'; 100]).await;
                let _ = tls.flush().await;
                tokio::time::sleep(Duration::from_secs(8)).await;
                let _ = tls.shutdown().await;
            })
        })
    });
    let started = Instant::now();
    let mut response = p.send(Call::new(Method::GET, "/download", Some(p.admin()))).await;
    assert_eq!(response.status(), StatusCode::OK);
    let (read, aborted) = read_out(&mut response).await;
    assert!(aborted, "an idle download completed after {read} bytes");
    assert!(started.elapsed() < Duration::from_secs(5), "{:?}", started.elapsed());
}

// --- C17 ---

pub(crate) async fn deadline_before_and_after_the_head(pool: PgPoolOptions, connect: PgConnectOptions) {
    // How long the module stalls: far past the route's 600 ms, so an answer within half of it is the
    // deadline's even on a loaded runner.
    const STALL: Duration = Duration::from_secs(30);
    let quick = json!([route(
        "slow",
        "/slow",
        &["GET"],
        json!({ "auth": "required", "permission": "API_ACCESS", "timeoutMs": 600 })
    )]);
    let p = Proxy::with(pool, connect, &[], quick).await;
    // Before the status line: `504`.
    p.script(|_| {
        Box::new(|mut tls: ModuleStream| {
            Box::pin(async move {
                tokio::time::sleep(STALL).await;
                let _ = tls.shutdown().await;
            })
        })
    });
    let started = Instant::now();
    let (status, code, body) = p.refused(Call::new(Method::GET, "/slow", Some(p.admin()))).await;
    assert_eq!(
        (status, code.as_str()),
        (StatusCode::GATEWAY_TIMEOUT, "MODULE_TIMEOUT"),
        "{body}"
    );
    assert!(started.elapsed() < STALL / 2, "{:?}", started.elapsed());
    // After it: the response is aborted, never completed.
    p.script(|_| {
        Box::new(|mut tls: ModuleStream| {
            Box::pin(async move {
                let head = b"HTTP/1.1 200 OK\r\ncontent-type: text/plain\r\nconnection: close\r\n\r\npart";
                let _ = tls.write_all(head).await;
                let _ = tls.flush().await;
                tokio::time::sleep(STALL).await;
                let _ = tls.shutdown().await;
            })
        })
    });
    let started = Instant::now();
    let mut response = p.send(Call::new(Method::GET, "/slow", Some(p.admin()))).await;
    assert_eq!(response.status(), StatusCode::OK);
    let cut = loop {
        match response.chunk().await {
            Ok(Some(_)) => {}
            Ok(None) => break false,
            Err(_) => break true,
        }
    };
    assert!(cut, "a late answer was completed");
    assert!(started.elapsed() < STALL / 2, "{:?}", started.elapsed());
}

pub(crate) async fn caps_answer_module_busy(pool: PgPoolOptions, connect: PgConnectOptions) {
    let settings = [
        ("modules.routes.max-in-flight", "2"),
        ("modules.routes.max-streams-per-tenant", "1"),
    ];
    let p = Proxy::with(pool, connect, &settings, routes()).await;
    p.script(|seen| {
        if seen.target().starts_with("/routes/events") {
            sse("data: hello\n\n", None)
        } else {
            respond(http(200, &[("content-type", "application/json")], b"{}"))
        }
    });
    // One open stream holds one call slot and the tenant's one stream slot.
    let (stream, _) = open_events(&p, p.admin()).await;
    let (status, code, _) = p
        .refused(Call::new(Method::GET, "/events", Some(p.admin())).stream())
        .await;
    assert_eq!(
        (status, code.as_str()),
        (StatusCode::SERVICE_UNAVAILABLE, "MODULE_BUSY")
    );
    // A second call takes the replica's last slot; a third is refused.
    let slow = Call::new(Method::POST, "/orders/1", Some(p.admin()));
    let _held = raw(&p, &slow, 10, b"ab").await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let response = p.send(Call::new(Method::GET, "/plans", Some(p.admin()))).await;
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(response.headers()["retry-after"], "1");
    drop(stream);
    // The closed stream gives its slots back.
    let started = Instant::now();
    loop {
        let response = p.send(Call::new(Method::GET, "/plans", Some(p.admin()))).await;
        if response.status() == StatusCode::OK {
            break;
        }
        assert!(started.elapsed() < WAIT, "the stream's slot never came back");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

pub(crate) async fn public_calls_cannot_take_the_tenants_other_slots(pool: PgPoolOptions, connect: PgConnectOptions) {
    let settings = [
        ("modules.routes.max-in-flight-per-tenant", "3"),
        ("modules.routes.max-in-flight-public-per-tenant", "1"),
    ];
    let p = Proxy::with(pool, connect, &settings, routes()).await;
    // One anonymous upload holds the tenant's one public slot.
    let hook = Call::new(Method::POST, "/webhooks/stripe", None);
    let _held = raw(&p, &hook, 10, b"ab").await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let (status, code, _) = p
        .refused(Call::new(Method::POST, "/webhooks/stripe", None).body("application/json", "{}"))
        .await;
    assert_eq!(
        (status, code.as_str()),
        (StatusCode::SERVICE_UNAVAILABLE, "MODULE_BUSY")
    );
    // A signed-in caller still gets through.
    assert_eq!(
        p.send(Call::new(Method::GET, "/plans", Some(p.admin()))).await.status(),
        StatusCode::OK
    );
}

pub(crate) async fn unreachable_reasons(pool: PgPoolOptions, connect: PgConnectOptions) {
    let p = Proxy::new(pool, connect).await;
    let reason = |body: &Value| {
        body["errors"][0]["meta"]["reason"]
            .as_str()
            .unwrap_or_default()
            .to_owned()
    };
    // RESET: the module closes without an answer.
    p.script(|_| {
        Box::new(|mut tls: ModuleStream| {
            Box::pin(async move {
                let _ = tls.write_all(b"not http at all\r\n\r\n").await;
                let _ = tls.shutdown().await;
            })
        })
    });
    let (status, code, body) = p.refused(Call::new(Method::GET, "/plans", Some(p.admin()))).await;
    assert_eq!(
        (status, code.as_str()),
        (StatusCode::BAD_GATEWAY, "MODULE_UNREACHABLE"),
        "{body}"
    );
    assert_eq!(reason(&body), "RESET");
    // BLOCKED: the module's host leaves the allowlist.
    let files = format!("[\"localhost:{}\"]", p.f.files_port);
    set_platform(&p, "net.egress.allowed-hosts", &files).await;
    let started = Instant::now();
    loop {
        let (status, code, body) = p.refused(Call::new(Method::GET, "/plans", Some(p.admin()))).await;
        if (status, code.as_str(), reason(&body).as_str()) == (StatusCode::BAD_GATEWAY, "MODULE_UNREACHABLE", "BLOCKED")
        {
            break;
        }
        assert!(started.elapsed() < WAIT, "never blocked: {body}");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// Sets a platform setting through the settings API, as an operator does.
async fn set_platform(p: &Proxy, key: &str, value: &str) {
    let h = &p.f.h;
    let body = json!({"data": {"type": "setting-values", "attributes": {
        "scope": "platform", "key": key, "value": serde_json::from_str::<Value>(value).unwrap()
    }}});
    let path = format!("/{}/api/admin/setting-values", h.a.slug);
    let (status, answer) = h
        .call(Method::POST, &path, &h.a, Some(h.a.admin), Some(body.clone()))
        .await;
    if status == StatusCode::CONFLICT {
        // The fixture set it already: update that row.
        let id = answer["errors"][0]["meta"]["id"].as_str().unwrap().to_owned();
        let mut body = body;
        body["data"]["id"] = json!(id);
        body["data"]["attributes"] = json!({ "value": serde_json::from_str::<Value>(value).unwrap() });
        let (status, answer) = h
            .call(
                Method::PATCH,
                &format!("{path}/{id}"),
                &h.a,
                Some(h.a.admin),
                Some(body),
            )
            .await;
        assert!(status.is_success(), "{status}: {answer}");
        return;
    }
    assert!(status.is_success(), "{status}: {answer}");
}

pub(crate) async fn no_error_names_the_module_address(pool: PgPoolOptions, connect: PgConnectOptions) {
    let p = Proxy::new(pool, connect).await;
    let port = p.f.module.port.to_string();
    let secret = "module-body-canary";
    let answers: Vec<Vec<u8>> = vec![
        http(
            500,
            &[("content-type", "application/json"), ("x-module", "header-canary")],
            secret.as_bytes(),
        ),
        http(302, &[("location", "https://elsewhere.example/header-canary")], b""),
        http(200, &[("content-type", "text/html")], secret.as_bytes()),
        http(
            200,
            &[("content-type", "application/json"), ("content-encoding", "gzip")],
            secret.as_bytes(),
        ),
        http(401, &[("content-type", "application/json")], secret.as_bytes()),
    ];
    let expected = [
        ("MODULE_ERROR", json!({ "status": 500 })),
        ("MODULE_RESPONSE_INVALID", json!({ "reason": "STATUS" })),
        ("MODULE_RESPONSE_INVALID", json!({ "reason": "CONTENT_TYPE" })),
        ("MODULE_RESPONSE_INVALID", json!({ "reason": "CONTENT_ENCODING" })),
        ("MODULE_CALL_REFUSED", json!({})),
    ];
    for (answer, (code, meta)) in answers.into_iter().zip(expected) {
        p.answers(answer);
        let response = p.send(Call::new(Method::GET, "/plans", Some(p.admin()))).await;
        assert_eq!(response.status(), StatusCode::BAD_GATEWAY, "{code}");
        assert!(response.headers().get("location").is_none() && response.headers().get("x-module").is_none());
        let text = response.text().await.unwrap();
        let body: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(body["errors"][0]["code"], code, "{text}");
        for (key, value) in meta.as_object().unwrap() {
            assert_eq!(&body["errors"][0]["meta"][key], value, "{text}");
        }
        for leaked in [secret, "header-canary", port.as_str(), "localhost", "elsewhere"] {
            assert!(!text.contains(leaked), "{leaked} in {text}");
        }
    }
    // A module `401` passes on a public route, with its body.
    p.answers(http(401, &[("content-type", "application/json")], b"{\"no\":1}"));
    let response = p
        .send(Call::new(Method::POST, "/webhooks/stripe", None).body("application/json", "{}"))
        .await;
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(&response.bytes().await.unwrap()[..], b"{\"no\":1}");
    // And what passes: status, allowed headers, a forced download.
    p.answers(http(
        201,
        &[
            ("content-type", "text/csv; charset=utf-8"),
            ("content-disposition", "inline; filename=\"report.csv\""),
            ("content-language", "nl"),
            ("set-cookie", "a=b"),
            ("cache-control", "public"),
        ],
        b"a,b\n",
    ));
    let response = p.send(Call::new(Method::GET, "/plans", Some(p.admin()))).await;
    assert_eq!(response.status(), StatusCode::CREATED);
    let headers = response.headers();
    assert_eq!(headers["content-disposition"], "attachment; filename=\"report.csv\"");
    assert_eq!(headers["content-language"], "nl");
    assert!(headers.get("set-cookie").is_none() && headers.get("cache-control").is_none());
    assert_eq!(&response.bytes().await.unwrap()[..], b"a,b\n");
}

// --- C18 ---

pub(crate) async fn sse_is_unbuffered(pool: PgPoolOptions, connect: PgConnectOptions) {
    let p = Proxy::new(pool, connect).await;
    p.script(|_| sse("data: hello\n\n", Some(Duration::from_secs(3))));
    let call = Call::new(Method::GET, "/events", Some(p.admin()))
        .stream()
        .header("last-event-id", "17");
    let started = Instant::now();
    let mut response = p.send(call).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["content-type"], "text/event-stream");
    assert!(response.headers().get("content-length").is_none());
    // Each event arrives as the module writes it, long before the stream ends.
    let first = response.chunk().await.unwrap().unwrap();
    assert_eq!(&first[..], b"data: hello\n\n");
    assert!(started.elapsed() < Duration::from_secs(2), "{:?}", started.elapsed());
    let second = tokio::time::timeout(Duration::from_secs(6), response.chunk())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(&second[..], b"data: tick 1\n\n");
    let [seen] = p.calls().try_into().unwrap();
    assert_eq!(seen.header("last-event-id").as_deref(), Some("17"));
    assert_eq!(seen.header("kn-access-token").as_deref(), Some(TOKEN_CANARY));
    // Without the access token's claims (a PAT, which the edge refuses) there is no stream.
    let (status, _, _) = p.refused(Call::new(Method::GET, "/events", Some(p.admin()))).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    // Anything but an event stream on a `2xx` is refused.
    p.answers(http(200, &[("content-type", "application/json")], b"{}"));
    let (status, code, body) = p
        .refused(Call::new(Method::GET, "/events", Some(p.admin())).stream())
        .await;
    assert_eq!(
        (status, code.as_str()),
        (StatusCode::BAD_GATEWAY, "MODULE_RESPONSE_INVALID"),
        "{body}"
    );
}

pub(crate) async fn sse_ends_at_idle_max_cexp_and_revocation(pool: PgPoolOptions, connect: PgConnectOptions) {
    let settings = [("modules.routes.stream-idle-timeout-ms", "1000")];
    let p = Proxy::with(pool, connect, &settings, routes()).await;
    // Idle: the module writes one event and then nothing.
    p.script(|_| sse("data: hello\n\n", None));
    let (response, _) = open_events(&p, p.admin()).await;
    let took = ended(response).await;
    assert!(
        took > Duration::from_millis(600) && took < Duration::from_secs(3),
        "idle: {took:?}"
    );
    // The credential's expiry (the same timer as `stream-max-seconds`, whichever is earlier).
    p.script(|_| sse("data: hello\n\n", Some(Duration::from_millis(200))));
    let mut call = Call::new(Method::GET, "/events", Some(p.admin()));
    call.credential = Some((now() + 2, Uuid::now_v7().to_string()));
    let mut response = p.send(call).await;
    assert_eq!(response.status(), StatusCode::OK);
    response.chunk().await.unwrap().unwrap();
    let took = ended(response).await;
    assert!(took < Duration::from_secs(4), "cexp: {took:?}");
    // Revocation: the marker of the token's `jti`.
    let (response, jti) = open_events(&p, p.admin()).await;
    let (other, _) = open_events(&p, p.admin()).await;
    p.revoke(&jti).await;
    let took = ended(response).await;
    assert!(took < Duration::from_secs(2), "revocation: {took:?}");
    // The other stream is still open.
    let mut other = other;
    assert!(
        tokio::time::timeout(Duration::from_secs(2), other.chunk())
            .await
            .unwrap()
            .unwrap()
            .is_some()
    );
    // An expired credential opens nothing.
    let mut call = Call::new(Method::GET, "/events", Some(p.admin()));
    call.credential = Some((now() - 1, Uuid::now_v7().to_string()));
    let response = p.send(call).await;
    if response.status() == StatusCode::OK {
        assert!(ended(response).await < Duration::from_secs(1));
    }
}

// --- C19 ---

pub(crate) async fn ws_handshake_is_signed_without_a_token(pool: PgPoolOptions, connect: PgConnectOptions) {
    let p = Proxy::new(pool, connect).await;
    p.script(|seen| ws(seen, Shake::Valid));
    let jti = Uuid::now_v7().to_string();
    let (mut socket, response) = p
        .socket("/live?room=1", p.admin(), now() + 3600, &jti, Some("chat.v2, chat.v1"))
        .await
        .unwrap();
    // The module's chosen subprotocol is core's.
    assert_eq!(response.headers()["sec-websocket-protocol"], "chat.v2");
    futures::SinkExt::send(&mut socket, Message::Text("hi".into()))
        .await
        .unwrap();
    assert_eq!(next_text(&mut socket).await, "echo:hi");
    let [seen] = p.calls().try_into().unwrap();
    assert_eq!(seen.target(), "/routes/live?room=1");
    assert!(seen.head.starts_with("GET "));
    let claims = claims_of(&seen);
    assert_eq!(claims["htm"], "GET");
    assert_eq!(claims["htu"], format!("{}/routes/live?room=1", p.f.base_url()));
    assert_eq!(claims["body_sha256"], kn_jose::sha256_b64url(""));
    assert_eq!(claims["route"]["key"], "live");
    assert_eq!(claims["caller"]["sub"], p.admin().to_string());
    assert!(claims.get("ath").is_none());
    assert!(seen.header("kn-access-token").is_none());
    assert!(seen.header("sec-websocket-extensions").is_none());
    assert_eq!(
        seen.header("sec-websocket-protocol").as_deref(),
        Some("chat.v2, chat.v1")
    );
    assert_eq!(seen.header("sec-websocket-version").as_deref(), Some("13"));
}

pub(crate) async fn ws_refuses_a_bad_module_handshake(pool: PgPoolOptions, connect: PgConnectOptions) {
    let p = Proxy::new(pool, connect).await;
    for shake in [Shake::BadAccept, Shake::Unoffered, Shake::Extension] {
        p.script(move |seen| ws(seen, shake));
        let jti = Uuid::now_v7().to_string();
        let refused = p
            .socket("/live", p.admin(), now() + 3600, &jti, Some("chat.v1"))
            .await
            .unwrap_err();
        let tungstenite::Error::Http(response) = refused else {
            panic!("not an HTTP refusal: {refused:?}");
        };
        assert_eq!(response.status(), StatusCode::BAD_GATEWAY);
        let body: Value = serde_json::from_slice(response.body().as_deref().unwrap_or_default()).unwrap();
        assert_eq!(body["errors"][0]["code"], "MODULE_RESPONSE_INVALID", "{body}");
        assert_eq!(body["errors"][0]["meta"]["reason"], "HANDSHAKE", "{body}");
    }
    // Any other module answer is an ordinary one.
    p.answers(http(404, &[("content-type", "application/json")], b"{\"gone\":true}"));
    let jti = Uuid::now_v7().to_string();
    let refused = p
        .socket("/live", p.admin(), now() + 3600, &jti, None)
        .await
        .unwrap_err();
    let tungstenite::Error::Http(response) = refused else {
        panic!("not an HTTP answer: {refused:?}");
    };
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
}

pub(crate) async fn ws_relays_and_passes_close_codes(pool: PgPoolOptions, connect: PgConnectOptions) {
    let p = Proxy::new(pool, connect).await;
    p.script(|seen| ws(seen, Shake::Valid));
    let mut socket = p.open_socket("/live").await;
    futures::SinkExt::send(&mut socket, Message::Text("one".into()))
        .await
        .unwrap();
    assert_eq!(next_text(&mut socket).await, "echo:one");
    let bytes = bytes::Bytes::from_static(&[0, 255, 1, 254]);
    futures::SinkExt::send(&mut socket, Message::Binary(bytes.clone()))
        .await
        .unwrap();
    match tokio::time::timeout(WAIT, socket.next()).await.unwrap() {
        Some(Ok(Message::Binary(got))) => assert_eq!(got, bytes),
        other => panic!("{other:?}"),
    }
    // The module's close reaches the caller with its code and reason.
    futures::SinkExt::send(&mut socket, Message::Text("close".into()))
        .await
        .unwrap();
    assert_eq!(close_code(&mut socket).await, (4321, "module says bye".to_owned()));
}

pub(crate) async fn ws_message_over_the_cap_closes_1009(pool: PgPoolOptions, connect: PgConnectOptions) {
    let settings = [("modules.routes.ws-max-message-bytes", "1024")];
    let p = Proxy::with(pool, connect, &settings, routes()).await;
    p.script(|seen| ws(seen, Shake::Valid));
    // From the caller.
    let mut socket = p.open_socket("/live").await;
    futures::SinkExt::send(&mut socket, Message::Text("y".repeat(1025).into()))
        .await
        .unwrap();
    assert_eq!(close_code(&mut socket).await.0, 1009);
    // From the module.
    let mut socket = p.open_socket("/live").await;
    futures::SinkExt::send(&mut socket, Message::Text("big".into()))
        .await
        .unwrap();
    assert_eq!(close_code(&mut socket).await.0, 1009);
    // At the cap a message passes.
    let mut socket = p.open_socket("/live").await;
    let at_cap = "z".repeat(1024 - "echo:".len());
    futures::SinkExt::send(&mut socket, Message::Text(at_cap.clone().into()))
        .await
        .unwrap();
    assert_eq!(next_text(&mut socket).await, format!("echo:{at_cap}"));
}

pub(crate) async fn ws_ends_4001_at_cexp_and_on_revocation(pool: PgPoolOptions, connect: PgConnectOptions) {
    let p = Proxy::new(pool, connect).await;
    p.script(|seen| ws(seen, Shake::Valid));
    let jti = Uuid::now_v7().to_string();
    let (mut socket, _) = p.socket("/live", p.admin(), now() + 2, &jti, None).await.unwrap();
    let started = Instant::now();
    assert_eq!(close_code(&mut socket).await.0, 4001);
    assert!(started.elapsed() < Duration::from_secs(4), "{:?}", started.elapsed());
    let jti = Uuid::now_v7().to_string();
    let (mut socket, _) = p.socket("/live", p.admin(), now() + 3600, &jti, None).await.unwrap();
    let mut other = p.open_socket("/live").await;
    p.revoke(&jti).await;
    let started = Instant::now();
    assert_eq!(close_code(&mut socket).await.0, 4001);
    assert!(started.elapsed() < Duration::from_secs(2), "{:?}", started.elapsed());
    futures::SinkExt::send(&mut other, Message::Text("still".into()))
        .await
        .unwrap();
    assert_eq!(next_text(&mut other).await, "echo:still");
}

// --- C20 ---

fn streaming(p: &Proxy) {
    p.script(|seen| {
        if seen.header("upgrade").is_some() {
            ws(seen, Shake::Valid)
        } else {
            sse("data: hello\n\n", Some(Duration::from_millis(200)))
        }
    });
}

pub(crate) async fn disable_ends_open_streams_within_2s(pool: PgPoolOptions, connect: PgConnectOptions) {
    let p = Proxy::new(pool, connect).await;
    streaming(&p);
    let (events, _) = open_events(&p, p.admin()).await;
    let mut socket = p.open_socket("/live").await;
    let (status, body) = p.f.patch_enabled(p.install, false, false).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let started = Instant::now();
    assert_eq!(close_code(&mut socket).await.0, 1001);
    ended(events).await;
    assert!(started.elapsed() < Duration::from_secs(2), "{:?}", started.elapsed());
}

pub(crate) async fn an_upgrade_that_drops_a_route_ends_its_streams(pool: PgPoolOptions, connect: PgConnectOptions) {
    let p = Proxy::new(pool, connect).await;
    streaming(&p);
    let (events, _) = open_events(&p, p.admin()).await;
    let mut socket = p.open_socket("/live").await;
    // 1.1.0 keeps `live` unchanged and drops `events`.
    let kept: Vec<Value> = routes()
        .as_array()
        .unwrap()
        .iter()
        .filter(|route| route["key"] != "events")
        .cloned()
        .collect();
    let next = p.f.stored(&version("1.1.0", json!(kept))).await;
    p.f.applied(&upgrade_of(p.install, &next), false).await;
    let took = ended(events).await;
    assert!(took < Duration::from_secs(2), "{took:?}");
    // The stream of the route that is served unchanged stays open.
    p.f.settled(p.install).await;
    futures::SinkExt::send(&mut socket, Message::Text("kept".into()))
        .await
        .unwrap();
    assert_eq!(next_text(&mut socket).await, "echo:kept");
}

pub(crate) async fn losing_the_permission_ends_the_stream(pool: PgPoolOptions, connect: PgConnectOptions) {
    let p = Proxy::new(pool, connect).await;
    streaming(&p);
    let h = &p.f.h;
    let member = h.user(&h.b, "member@tenant-b.example.com", "Standard User").await;
    let (events, _) = open_events(&p, member).await;
    let (admin_events, _) = open_events(&p, p.admin()).await;
    let jti = Uuid::now_v7().to_string();
    let (mut socket, _) = p.socket("/live", member, now() + 3600, &jti, None).await.unwrap();
    // `Read Only` holds no `API_ACCESS`.
    let read_only = h.profile(&h.b, "Read Only").await;
    h.write_user(&h.b, &PLATFORM, Some(member), json!({"profileId": read_only}))
        .await
        .unwrap();
    let started = Instant::now();
    assert_eq!(close_code(&mut socket).await.0, 4001);
    ended(events).await;
    assert!(started.elapsed() < Duration::from_secs(2), "{:?}", started.elapsed());
    let mut admin_events = admin_events;
    assert!(
        tokio::time::timeout(Duration::from_secs(2), admin_events.chunk())
            .await
            .unwrap()
            .unwrap()
            .is_some(),
        "another caller's stream stays open"
    );
}

pub(crate) async fn an_unroutable_tenant_ends_its_streams(pool: PgPoolOptions, connect: PgConnectOptions) {
    let p = Proxy::new(pool, connect).await;
    streaming(&p);
    let h = &p.f.h;
    let (events, _) = open_events(&p, p.admin()).await;
    let mut socket = p.open_socket("/live").await;
    let body = json!({"data": {"type": "tenants", "id": h.b.uuid(), "attributes": {"status": "SUSPENDED"}}});
    let path = format!("/{}/api/admin/tenants/{}", h.a.slug, h.b.uuid());
    let (status, body) = h.call(Method::PATCH, &path, &h.a, Some(h.a.admin), Some(body)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let started = Instant::now();
    assert_eq!(close_code(&mut socket).await.0, 4001);
    ended(events).await;
    assert!(started.elapsed() < Duration::from_secs(2), "{:?}", started.elapsed());
}

pub(crate) async fn reloaded_rechecks_every_stream(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::private(pool, connect, &[]).await;
    let stored = f.stored(&version("1.0.0", routes())).await;
    let (install, _) = f.install(&stored).await;
    f.settled(install).await;
    let p = Proxy { f, install };
    streaming(&p);
    let (events, _) = open_events(&p, p.admin()).await;
    // The install is disabled behind every event's back.
    let mut admin = p.f.h.tdb.admin().await;
    sqlx::query("UPDATE tenant_module SET enabled = false WHERE id = $1")
        .bind(p.install)
        .execute(&mut admin)
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    // Losing the connection is a `reloaded` delivery: every stream is checked again.
    let server = p.f.h._server.clone();
    tokio::task::spawn_blocking(move || server.private().restart())
        .await
        .unwrap();
    let started = Instant::now();
    let mut events = events;
    let end = tokio::time::timeout(Duration::from_secs(40), async {
        while let Ok(Some(_)) = events.chunk().await {}
    })
    .await;
    assert!(end.is_ok(), "the stream outlived the reload: {:?}", started.elapsed());
}

// --- C21 ---

pub(crate) async fn metrics_carry_no_tenant_or_module_label(pool: PgPoolOptions, connect: PgConnectOptions) {
    use crate::module_routes::metrics;
    let p = Proxy::new(pool, connect).await;
    assert_eq!(
        p.send(Call::new(Method::GET, "/plans", Some(p.admin()))).await.status(),
        StatusCode::OK
    );
    // The instruments take exactly these labels, from closed sets: nothing of the tenant, the
    // module, the route key or the path can reach one.
    let labels = metrics::call_labels("2xx", "http", "required");
    let keys: Vec<&str> = labels.iter().map(|label| label.key.as_str()).collect();
    assert_eq!(keys, ["outcome", "kind", "auth"]);
    let kinds = [kn_routes::Kind::Http, kn_routes::Kind::Sse, kn_routes::Kind::Ws].map(metrics::kind_label);
    assert_eq!(kinds, ["http", "sse", "ws"]);
    let auths = [kn_routes::Auth::Public, kn_routes::Auth::Required].map(metrics::auth_label);
    assert_eq!(auths, ["public", "required"]);
    assert_eq!([200, 404, 502].map(metrics::class), ["2xx", "4xx", "5xx"]);
    // An outcome is the answer's class or the refusal's code.
    let (_, code, _) = p.refused(Call::new(Method::GET, "/nothing", Some(p.admin()))).await;
    assert_eq!(code, "NOT_FOUND");
}

/// The instruments' exported values (C21), read back through an in-memory exporter: one sample
/// per call, labelled by outcome, kind and auth; one duration per call by kind; the open-stream
/// gauge up while an `sse` stream and a socket are open and back to zero after they end.
pub(crate) async fn metrics_record_each_calls_values(pool: PgPoolOptions, connect: PgConnectOptions) {
    use std::collections::BTreeMap;

    use opentelemetry_sdk::metrics::data::{AggregatedMetrics, MetricData, ResourceMetrics};
    use opentelemetry_sdk::metrics::{InMemoryMetricExporter, PeriodicReader, SdkMeterProvider};

    fn flush(provider: &SdkMeterProvider, exporter: &InMemoryMetricExporter) -> Vec<ResourceMetrics> {
        exporter.reset();
        provider.force_flush().unwrap();
        exporter.get_finished_metrics().unwrap()
    }
    /// Flushes until `want` holds or the wait ends: a stream's gauge moves in its relay task.
    async fn settled(
        provider: &SdkMeterProvider,
        exporter: &InMemoryMetricExporter,
        want: impl Fn(&[ResourceMetrics]) -> bool,
    ) -> Vec<ResourceMetrics> {
        let started = Instant::now();
        loop {
            let finished = flush(provider, exporter);
            if want(&finished) || started.elapsed() > WAIT {
                return finished;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    // The proxy makes its instruments on the global meter when the process is wired, so the
    // provider goes in first. nextest runs each test in a process of its own, so no other test's
    // calls reach it.
    let exporter = InMemoryMetricExporter::default();
    let provider = SdkMeterProvider::builder()
        .with_reader(PeriodicReader::builder(exporter.clone()).build())
        .build();
    opentelemetry::global::set_meter_provider(provider.clone());
    let points = |finished: &[ResourceMetrics], name: &str| -> BTreeMap<String, (u64, f64)> {
        let mut points = BTreeMap::new();
        let metrics = finished
            .iter()
            .flat_map(|resource| resource.scope_metrics())
            .flat_map(|scope| scope.metrics())
            .filter(|metric| metric.name() == name);
        let key = |attributes: Vec<&opentelemetry::KeyValue>| {
            let mut labels: Vec<String> = attributes
                .iter()
                .map(|kv| format!("{}={}", kv.key.as_str(), kv.value))
                .collect();
            labels.sort();
            labels.join(",")
        };
        for metric in metrics {
            match metric.data() {
                AggregatedMetrics::U64(MetricData::Sum(data)) => {
                    for point in data.data_points() {
                        points.insert(key(point.attributes().collect()), (point.value(), 0.0));
                    }
                }
                AggregatedMetrics::I64(MetricData::Sum(data)) => {
                    for point in data.data_points() {
                        let value = u64::try_from(point.value()).expect("never below zero");
                        points.insert(key(point.attributes().collect()), (value, 0.0));
                    }
                }
                AggregatedMetrics::F64(MetricData::Histogram(data)) => {
                    assert_eq!(metric.unit(), "s");
                    for point in data.data_points() {
                        points.insert(key(point.attributes().collect()), (point.count(), point.sum()));
                    }
                }
                _ => panic!("{name}: an unexpected aggregation"),
            }
        }
        points
    };
    let counts = |points: BTreeMap<String, (u64, f64)>| -> BTreeMap<String, u64> {
        points.into_iter().map(|(key, (count, _))| (key, count)).collect()
    };

    let p = Proxy::new(pool, connect).await;
    p.script(|seen| match seen.target().split('?').next().unwrap_or_default() {
        "/routes/events" => sse("data: hello\n\n", None),
        "/routes/live" => ws(seen, Shake::Valid),
        "/routes/orders/gone" => respond(http(404, &[("content-type", "application/json")], b"{}")),
        _ => respond(http(200, &[("content-type", "application/json")], b"{}")),
    });
    for target in ["/plans", "/plans?x=1"] {
        assert_eq!(
            p.send(Call::new(Method::GET, target, Some(p.admin()))).await.status(),
            StatusCode::OK
        );
    }
    let mut hook = Call::new(Method::POST, "/webhooks/stripe", None).body("application/json", "{}");
    hook.cip = Some("203.0.113.77");
    assert_eq!(p.send(hook).await.status(), StatusCode::OK);
    assert_eq!(
        p.send(Call::new(Method::GET, "/orders/gone", Some(p.admin())))
            .await
            .status(),
        StatusCode::NOT_FOUND
    );
    let (_, code, _) = p.refused(Call::new(Method::GET, "/nothing", Some(p.admin()))).await;
    assert_eq!(code, "NOT_FOUND");
    let (events, _) = open_events(&p, p.admin()).await;
    let mut socket = p.open_socket("/live").await;
    futures::SinkExt::send(&mut socket, Message::Text("one".into()))
        .await
        .unwrap();
    assert_eq!(next_text(&mut socket).await, "echo:one");

    let open = |finished: &[ResourceMetrics]| counts(points(finished, "kn.module.route.streams.open"));
    let both_open = BTreeMap::from([("kind=sse".to_owned(), 1), ("kind=ws".to_owned(), 1)]);
    let finished = settled(&provider, &exporter, |finished| open(finished) == both_open).await;
    assert_eq!(open(&finished), both_open);
    // One sample per call: the answer's class, or the refusal's code before a route matched
    // (labelled as the default kind and auth), and nothing else.
    assert_eq!(
        counts(points(&finished, "kn.module.route.calls")),
        BTreeMap::from([
            ("auth=public,kind=http,outcome=2xx".to_owned(), 1),
            ("auth=required,kind=http,outcome=2xx".to_owned(), 2),
            ("auth=required,kind=http,outcome=4xx".to_owned(), 1),
            ("auth=required,kind=http,outcome=NOT_FOUND".to_owned(), 1),
            ("auth=required,kind=sse,outcome=2xx".to_owned(), 1),
            ("auth=required,kind=ws,outcome=1xx".to_owned(), 1),
        ])
    );
    // One duration per call, by kind only, in seconds: each under the wait.
    let durations = points(&finished, "kn.module.route.call.duration");
    assert_eq!(
        durations.keys().cloned().collect::<Vec<_>>(),
        ["kind=http", "kind=sse", "kind=ws"]
    );
    for (kind, (count, sum)) in &durations {
        let want = if kind == "kind=http" { 5 } else { 1 };
        assert_eq!(*count, want, "{kind}");
        #[allow(clippy::cast_precision_loss)]
        let bound = WAIT.as_secs_f64() * want as f64;
        assert!(*sum > 0.0 && *sum < bound, "{kind}: {sum}");
    }

    // Both streams end: the gauge goes back to zero for each kind.
    drop(events);
    let _ = socket.close(None).await;
    drop(socket);
    let closed = BTreeMap::from([("kind=sse".to_owned(), 0), ("kind=ws".to_owned(), 0)]);
    let finished = settled(&provider, &exporter, |finished| open(finished) == closed).await;
    assert_eq!(open(&finished), closed);
}

pub(crate) async fn spans_carry_no_query_body_or_header_value(pool: PgPoolOptions, connect: PgConnectOptions) {
    use tracing_subscriber::layer::SubscriberExt as _;
    let p = Proxy::new(pool, connect).await;
    let lines = Lines::default();
    let subscriber = tracing_subscriber::registry().with(lines.clone());
    {
        let _guard = tracing::subscriber::set_default(subscriber);
        let call = Call::new(Method::POST, "/orders/rest-canary?q=query-canary", Some(p.admin()))
            .body("application/json", "{\"secret\":\"body-canary\"}")
            .header("accept", "header-canary/json");
        assert_eq!(p.send(call).await.status(), StatusCode::OK);
        p.answers(http(500, &[("content-type", "text/plain")], b"answer-canary"));
        let call = Call::new(Method::GET, "/orders/rest-canary?q=query-canary", Some(p.admin()));
        assert_eq!(p.send(call).await.status(), StatusCode::BAD_GATEWAY);
    }
    let lines = lines.0.lock().unwrap().clone();
    // The proxy's span (its creation and its recorded fields) and its own events.
    let ours: Vec<&str> = lines
        .iter()
        .map(String::as_str)
        .filter(|line| {
            line.starts_with("module route call") || line.starts_with(' ') || line.starts_with("kn_core::module_routes")
        })
        .collect();
    assert!(
        ours.iter().any(|line| line.starts_with("module route call")),
        "the proxy's span was not captured: {lines:?}"
    );
    let recorded = ours.join("\n");
    for field in ["kind=http", "auth=required", "status=200", "status=502"] {
        assert!(recorded.contains(field), "{field} missing in {recorded}");
    }
    for canary in [
        "query-canary",
        "body-canary",
        "header-canary",
        "answer-canary",
        "rest-canary",
        TOKEN_CANARY,
    ] {
        assert!(!recorded.contains(canary), "{canary} was recorded");
    }
}

// --- Kn-dev spec p5/01 C10, C13, R2/R3: acting routes and delegated tokens ---

/// What the identity stand-in answers a delegation grant with: delegated tokens
/// `{DELEGATED_CANARY}-{n}` living `expires_in` seconds, or a refusal.
const DELEGATED_CANARY: &str = "p501-delegated-token-canary";

/// The second module of [`Proxy::second`].
const SECOND: &str = "acc-y";

/// How the stand-in answers a delegation grant.
#[derive(Clone, Debug)]
struct Minting {
    expires_in: u64,
    refuse: bool,
    delay: Duration,
    minted: u64,
}

/// [`routes`] and the acting ones: `/act` (the default 30 s timeout), `/act-quick` (5 s),
/// `/act-slow` (60 s) and the event stream `/act-events`.
fn acting_routes() -> Value {
    let acting = |extra: Value| {
        let mut route = json!({ "auth": "required", "permission": "API_ACCESS", "actsFor": "caller" });
        if let (Some(route), Some(extra)) = (route.as_object_mut(), extra.as_object()) {
            route.extend(extra.clone());
        }
        route
    };
    let mut all = routes().as_array().unwrap().clone();
    all.extend([
        route("act", "/act", &["GET", "POST"], acting(json!({}))),
        route(
            "act-quick",
            "/act-quick",
            &["GET"],
            acting(json!({ "timeoutMs": 5000 })),
        ),
        route("act-slow", "/act-slow", &["GET"], acting(json!({ "timeoutMs": 60000 }))),
        route("act-events", "/act-events", &["GET"], acting(json!({ "kind": "sse" }))),
    ]);
    Value::Array(all)
}

/// The JWS `assertion` of a grant request the identity stand-in received, if any.
fn grant_assertion(seen: &Seen) -> Option<String> {
    url::form_urlencoded::parse(&seen.body)
        .find(|(name, _)| name == "assertion")
        .map(|(_, value)| value.into_owned())
}

/// Whether `seen` is a delegation grant request (`typ` `kn-delegation-grant+jwt`).
fn is_delegation(seen: &Seen) -> bool {
    grant_assertion(seen)
        .and_then(|assertion| kn_jose::jws::decode(&assertion, 16_384).ok())
        .is_some_and(|decoded| decoded.header["typ"] == kn_jose::grant::DELEGATION_TYP)
}

impl Proxy {
    /// [`Proxy::with`] on [`acting_routes`], the identity stand-in answering delegation grants
    /// as `minting` says.
    async fn acting(
        pool: PgPoolOptions,
        connect: PgConnectOptions,
        settings: &[(&str, &str)],
    ) -> (Self, Arc<Mutex<Minting>>) {
        Self::acting_on(pool, connect, settings, acting_routes()).await
    }

    /// [`Proxy::acting`] on `routes`.
    async fn acting_on(
        pool: PgPoolOptions,
        connect: PgConnectOptions,
        settings: &[(&str, &str)],
        routes: Value,
    ) -> (Self, Arc<Mutex<Minting>>) {
        // Fewer `reloaded` deliveries on a loaded host: two missed heartbeats drop every token.
        let mut all = vec![("events.broadcast.idle-heartbeat-ms", "30000")];
        all.extend_from_slice(settings);
        let p = Self::with(pool, connect, &all, routes).await;
        let minting = Arc::new(Mutex::new(Minting {
            expires_in: 300,
            refuse: false,
            delay: Duration::ZERO,
            minted: 0,
        }));
        let script = minting.clone();
        *p.f._identity.respond.lock().unwrap() = Some(Arc::new(move |seen: &Seen| {
            if !is_delegation(seen) {
                return None;
            }
            let mut minting = script.lock().unwrap();
            let mut answer = if minting.refuse {
                let mut answer = Answer::ok(r#"{"error":"invalid_grant"}"#);
                answer.status = 400;
                answer
            } else {
                minting.minted += 1;
                super::super::module_calls::token_answer(
                    &format!("{DELEGATED_CANARY}-{}", minting.minted),
                    minting.expires_in,
                )
            };
            answer.delay = minting.delay;
            Some(answer)
        }));
        (p, minting)
    }

    /// A second install, of [`SECOND`] with the same routes; its id.
    async fn second(&self) -> Uuid {
        let stored = self.f.stored(&version_of(SECOND, "1.0.0", acting_routes())).await;
        let (install, _) = self.f.install(&stored).await;
        assert_eq!(self.f.settled(install).await.status, "active");
        assert!(
            self.f
                .h
                .running
                .authorization
                .settled(self.f.h.b.id, Duration::from_secs(30))
                .await
        );
        install
    }

    /// The claims of every delegation grant request kn-identity received, oldest first.
    fn delegations(&self) -> Vec<Value> {
        self.f
            ._identity
            .requests()
            .iter()
            .filter(|seen| is_delegation(seen))
            .filter_map(grant_assertion)
            .map(|assertion| Value::Object(kn_jose::jws::decode(&assertion, 16_384).unwrap().claims))
            .collect()
    }

    /// The process's token client, observed.
    fn tokens(&self) -> core_modules::token::TokenClient {
        self.f
            .h
            .running
            .module_routes
            .calls()
            .expect("the process makes module calls")
            .tokens()
            .clone()
    }

    /// `user`'s new PAT in tenant `b`, minted through the API with a session; its id.
    async fn pat(&self, user: Uuid, name: &str) -> Uuid {
        let expires = jiff::Timestamp::now() + jiff::SignedDuration::from_hours(24);
        let body = json!({"data": {"type": "personal-access-tokens", "attributes": {"name": name, "expiresAt": expires.to_string()}}});
        let path = format!("/{}/api/me/tokens", self.f.h.b.slug);
        let (status, body) = self
            .f
            .h
            .call(Method::POST, &path, &self.f.h.b, Some(user), Some(body))
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        crate::testing::parse_any(body["data"]["id"].as_str().unwrap()).unwrap()
    }

    /// Revokes `user`'s PAT `id` through the API.
    async fn revoke_pat(&self, user: Uuid, id: Uuid) {
        let path = format!("/{}/api/me/tokens/{id}", self.f.h.b.slug);
        let (status, body) = self
            .f
            .h
            .call(Method::DELETE, &path, &self.f.h.b, Some(user), None)
            .await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    }

    /// Waits up to 10 s for the delegated-token cache to hold `len` entries.
    async fn cached(&self, len: usize) {
        let tokens = self.tokens();
        for _ in 0..100 {
            if tokens.delegated_len() == len {
                return;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert_eq!(tokens.delegated_len(), len, "the delegated-token cache");
    }

    /// Waits until every principal invalidation the setup enqueued is relayed, and a second for
    /// its delivery: a late one would drop tokens a test means to see cached.
    async fn quiet(&self) {
        for _ in 0..100 {
            let mut admin = self.f.h.tdb.admin().await;
            let queued: i64 = sqlx::query_scalar("SELECT count(*) FROM outbox WHERE kind LIKE 'kn.inval.%'")
                .fetch_one(&mut admin)
                .await
                .unwrap();
            if queued == 0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }

    /// Caches the install's principal token (a plain route call): it goes only on a principal
    /// invalidation of the install or a `reloaded` delivery, which drops every token.
    async fn sentinel(&self) {
        let response = self.send(Call::new(Method::GET, "/plans", Some(self.admin()))).await;
        assert_eq!(response.status(), StatusCode::OK);
        assert!(!self.tokens().is_empty(), "the principal token is cached");
    }

    /// Whether [`Self::sentinel`]'s token is still cached: no `reloaded` delivery dropped every
    /// token since.
    fn sentinel_kept(&self) -> bool {
        !self.tokens().is_empty()
    }

    /// The `kn-access-token` the module received on its last route call.
    fn last_token(&self) -> Option<String> {
        self.calls().last().and_then(|seen| seen.header("kn-access-token"))
    }
}

pub(crate) async fn an_acting_route_sends_the_delegated_token_not_the_principal_token(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let (p, _) = Proxy::acting(pool, connect, &[]).await;
    let principal = p.f.row(p.install).await.unwrap().principal;
    let jti = Uuid::now_v7().to_string();
    let call = Call::acting(Method::POST, "/act", p.admin(), &jti).body("application/json", "{}");
    let cexp = call.credential.clone().unwrap().0;
    assert_eq!(p.send(call).await.status(), StatusCode::OK);
    let [seen] = p.calls().try_into().unwrap();
    let token = seen.header("kn-access-token").unwrap();
    assert_eq!(token, format!("{DELEGATED_CANARY}-1"));
    assert_ne!(token, TOKEN_CANARY, "never the principal token");
    let claims = claims_of(&seen);
    assert_eq!(
        claims["ath"],
        kn_jose::sha256_b64url(&token),
        "ath binds the delegated token"
    );
    assert_eq!(claims["route"]["actsFor"], "caller", "{claims}");
    assert_eq!(claims["route"]["key"], "act", "{claims}");
    assert_eq!(claims["caller"]["sub"], p.admin().to_string(), "{claims}");
    // What core asked kn-identity for: the caller, through the install's principal, bound to the
    // caller's access token, outliving the route's 30 s timeout.
    let [grant] = p.delegations().try_into().unwrap();
    assert_eq!(grant["sub"], p.admin().to_string(), "{grant}");
    assert_eq!(grant["act"], json!({ "sub": principal }), "{grant}");
    assert_eq!(grant["tenant_module_id"], p.install.to_string(), "{grant}");
    assert_eq!(grant["tenant_id"], p.f.h.b.uuid().to_string(), "{grant}");
    assert_eq!(
        grant["source"],
        json!({ "type": "access-token", "jti": jti, "exp": cexp }),
        "{grant}"
    );
    assert_eq!(grant["min_lifetime"], 30, "{grant}");
    // A route without `actsFor` is unchanged: the principal token, no `actsFor`.
    assert_eq!(
        p.send(Call::new(Method::GET, "/plans", Some(p.admin()))).await.status(),
        StatusCode::OK
    );
    let plans = p.calls().pop().unwrap();
    assert_eq!(plans.header("kn-access-token").as_deref(), Some(TOKEN_CANARY));
    assert!(claims_of(&plans)["route"].get("actsFor").is_none());
    assert_eq!(p.delegations().len(), 1, "a plain route asks for no delegated token");
    // An acting route without the caller's credential claims is `401`, and nothing is sent.
    let (status, code, body) = p.refused(Call::new(Method::GET, "/act", Some(p.admin()))).await;
    assert_eq!(
        (status, code.as_str()),
        (StatusCode::UNAUTHORIZED, "UNAUTHORIZED"),
        "{body}"
    );
    assert_eq!(p.calls().len(), 2);
}

pub(crate) async fn a_revoked_pat_source_is_401_before_any_call(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (p, _) = Proxy::acting(pool, connect, &[]).await;
    let admin = p.admin();
    let id = p.pat(admin, "acting").await;
    assert_eq!(
        p.send(Call::with_pat(Method::GET, "/act", admin, id)).await.status(),
        StatusCode::OK
    );
    let [grant] = p.delegations().try_into().unwrap();
    assert_eq!(grant["source"]["type"], "pat", "{grant}");
    assert_eq!(grant["source"]["id"], id.to_string(), "{grant}");
    assert_eq!(p.tokens().delegated_len(), 1);
    p.revoke_pat(admin, id).await;
    // The table refuses it at once; the `pid.` marker, once core's view holds it, drops the
    // cached token too.
    let mut dropped = false;
    for _ in 0..100 {
        let (status, code, body) = p.refused(Call::with_pat(Method::GET, "/act", admin, id)).await;
        assert_eq!(
            (status, code.as_str()),
            (StatusCode::UNAUTHORIZED, "UNAUTHORIZED"),
            "{body}"
        );
        if p.tokens().delegated_len() == 0 {
            dropped = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(dropped, "the revoked PAT's cached token was never dropped");
    assert_eq!(p.calls().len(), 1, "nothing is sent after the revoke");
    assert_eq!(p.delegations().len(), 1, "no token is asked for a revoked source");
}

pub(crate) async fn a_failed_delegation_is_503_and_nothing_is_sent(pool: PgPoolOptions, connect: PgConnectOptions) {
    let settings = [(core_modules::token::TIMEOUT, "500")];
    let (p, minting) = Proxy::acting(pool, connect, &settings).await;
    let check = |response: reqwest::Response| async move {
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(response.headers()["retry-after"], "1");
        let body: Value = serde_json::from_slice(&response.bytes().await.unwrap()).unwrap();
        assert_eq!(body["errors"][0]["code"], "MODULE_TOKEN_UNAVAILABLE", "{body}");
    };
    // Refused by kn-identity.
    minting.lock().unwrap().refuse = true;
    let jti = Uuid::now_v7().to_string();
    check(p.send(Call::acting(Method::GET, "/act", p.admin(), &jti)).await).await;
    assert_eq!(p.delegations().len(), 1);
    // Past the request's deadline.
    {
        let mut minting = minting.lock().unwrap();
        minting.refuse = false;
        minting.delay = Duration::from_millis(1500);
    }
    check(p.send(Call::acting(Method::GET, "/act", p.admin(), &jti)).await).await;
    assert!(p.calls().is_empty(), "a call is never sent without its delegated token");
    assert_eq!(p.tokens().delegated_len(), 0, "a failure caches nothing");
    // Once kn-identity answers, the call goes.
    minting.lock().unwrap().delay = Duration::ZERO;
    assert_eq!(
        p.send(Call::acting(Method::GET, "/act", p.admin(), &jti))
            .await
            .status(),
        StatusCode::OK
    );
    assert!(p.last_token().unwrap().starts_with(DELEGATED_CANARY));
}

/// Attempts of a cache test: a `reloaded` delivery of the invalidation consumer (missed heartbeats
/// on a loaded host) drops every cached token, which no case can tell from what it checks.
const CACHE_ATTEMPTS: usize = 5;

pub(crate) async fn the_cache_is_keyed_by_install_caller_and_source(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (p, _) = Proxy::acting(pool, connect, &[]).await;
    let admin = p.admin();
    let member =
        p.f.h
            .user(&p.f.h.b, "member@tenant-b.example.com", "Standard User")
            .await;
    let second = p.second().await;
    p.quiet().await;
    for attempt in 1..=CACHE_ATTEMPTS {
        p.tokens().drop_all();
        p.sentinel().await;
        let drops = p.tokens().drops();
        let base = p.delegations().len();
        let (a, b) = (Uuid::now_v7().to_string(), Uuid::now_v7().to_string());
        // (install, caller, source): each distinct key mints once, each repeat reuses.
        let keys: [(&str, Uuid, &str); 4] = [
            (MODULE, admin, &a),
            (MODULE, admin, &b),
            (MODULE, member, &a),
            (SECOND, admin, &a),
        ];
        let mut tokens = Vec::new();
        for (module, user, jti) in keys {
            let response = p.send_to(module, Call::acting(Method::GET, "/act", user, jti)).await;
            assert_eq!(response.status(), StatusCode::OK, "{module} {user} {jti}");
            tokens.push(p.last_token().unwrap());
        }
        let mut repeats = Vec::new();
        for (module, user, jti) in keys {
            let response = p.send_to(module, Call::acting(Method::GET, "/act", user, jti)).await;
            assert_eq!(response.status(), StatusCode::OK);
            repeats.push(p.last_token().unwrap());
        }
        // Any drop during the attempt: a `reloaded` delivery, or a setup user's or install's
        // `kn.inval.principal` delivered late (the outbox is empty before the consumer has seen
        // it). An acting call can cache the principal token again, so the sentinel alone misses
        // a drop; the cache's drop count does not.
        if p.tokens().drops() != drops && attempt < CACHE_ATTEMPTS {
            continue;
        }
        let grants = p.delegations()[base..].to_vec();
        let seen: Vec<(String, String, String)> = grants
            .iter()
            .map(|g| {
                (
                    g["tenant_module_id"].as_str().unwrap().to_owned(),
                    g["sub"].as_str().unwrap().to_owned(),
                    g["source"]["jti"].as_str().unwrap().to_owned(),
                )
            })
            .collect();
        let (first, other) = (p.install.to_string(), second.to_string());
        assert_eq!(
            seen,
            [
                (first.clone(), admin.to_string(), a.clone()),
                (first.clone(), admin.to_string(), b.clone()),
                (first, member.to_string(), a.clone()),
                (other, admin.to_string(), a.clone()),
            ],
            "one mint per key, and repeats mint nothing"
        );
        let mut distinct = tokens.clone();
        distinct.sort_unstable();
        distinct.dedup();
        assert_eq!(distinct.len(), 4, "every key has its own token: {tokens:?}");
        assert_eq!(repeats, tokens, "each key reuses its own token");
        assert_eq!(p.tokens().delegated_len(), 4);
        return;
    }
}

pub(crate) async fn the_cache_drops_on_either_users_invalidation_and_on_the_source_marker(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    const HOST: Actor = Actor::Platform(core_metadata::PlatformWriter::MODULE_HOST);
    let (p, _) = Proxy::acting(pool, connect, &[]).await;
    let h = &p.f.h;
    let admin = p.admin();
    let member = h.user(&h.b, "member@tenant-b.example.com", "Standard User").await;
    let principal = p.f.row(p.install).await.unwrap().principal;
    p.quiet().await;
    let send = |user: Uuid, jti: String| {
        let p = &p;
        async move {
            let response = p.send(Call::acting(Method::GET, "/act", user, &jti)).await;
            assert_eq!(response.status(), StatusCode::OK);
        }
    };
    let a = Uuid::now_v7().to_string();
    for attempt in 1..=CACHE_ATTEMPTS {
        let tokens = p.tokens();
        tokens.drop_all();
        p.sentinel().await;
        let b = Uuid::now_v7().to_string();
        send(member, a.clone()).await;
        send(admin, b.clone()).await;
        assert_eq!(tokens.delegated_len(), 2);
        let base = p.delegations().len();
        // The caller's `kn.inval.principal.<id>`: only the member's token goes.
        let email = format!("renamed-{attempt}@tenant-b.example.com");
        h.write_user(&h.b, &PLATFORM, Some(member), json!({ "email": email }))
            .await
            .unwrap();
        for _ in 0..100 {
            if tokens.delegated_len() <= 1 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let dropped = tokens.delegated_len();
        // From here to `admin_again` no drop is expected: one would be a late delivery.
        let drops = tokens.drops();
        send(member, a.clone()).await;
        let member_again = p.delegations().len() - base;
        send(admin, b.clone()).await;
        let admin_again = p.delegations().len() - base - member_again;
        let quiet = tokens.drops() == drops;
        // The source's marker: the next call with it is `401` and drops its token; others stay.
        p.revoke(&b).await;
        let mut refused = false;
        for _ in 0..100 {
            let response = p.send(Call::acting(Method::GET, "/act", admin, &b)).await;
            if response.status() == StatusCode::UNAUTHORIZED {
                refused = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let left = tokens.delegated_len();
        if (!p.sentinel_kept() || !quiet) && attempt < CACHE_ATTEMPTS {
            continue;
        }
        assert_eq!(dropped, 1, "the member's invalidation drops its token alone");
        assert_eq!(member_again, 1, "the member's token is minted again");
        assert_eq!(admin_again, 0, "the admin's is still cached");
        assert!(refused, "the revoked source was never refused");
        assert_eq!(left, 1, "only the revoked source's token is dropped");
        break;
    }
    // The principal's `kn.inval.principal.<id>` drops every token of the install.
    h.write_user(&h.b, &HOST, Some(principal), json!({"status": "INACTIVE"}))
        .await
        .unwrap();
    p.cached(0).await;
    h.write_user(&h.b, &HOST, Some(principal), json!({"status": "ACTIVE"}))
        .await
        .unwrap();
    let before = p.delegations().len();
    let mut answered = StatusCode::SERVICE_UNAVAILABLE;
    for _ in 0..100 {
        answered = p.send(Call::acting(Method::GET, "/act", member, &a)).await.status();
        if answered == StatusCode::OK {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(answered, StatusCode::OK);
    assert!(p.delegations().len() > before, "the member's token is minted again");
}

pub(crate) async fn the_cache_is_bounded(pool: PgPoolOptions, connect: PgConnectOptions) {
    let settings = [(core_modules::token::DELEGATED_CACHE_ENTRIES, "100")];
    let (p, _) = Proxy::acting(pool, connect, &settings).await;
    for attempt in 1..=CACHE_ATTEMPTS {
        p.tokens().drop_all();
        p.sentinel().await;
        let drops = p.tokens().drops();
        let base = p.delegations().len();
        let sources: Vec<String> = (0..101).map(|_| Uuid::now_v7().to_string()).collect();
        for jti in &sources {
            let response = p.send(Call::acting(Method::GET, "/act", p.admin(), jti)).await;
            assert_eq!(response.status(), StatusCode::OK);
        }
        let full = (p.delegations().len() - base, p.tokens().delegated_len());
        // The least recently used went first: the first source is minted again, the last is cached.
        let response = p.send(Call::acting(Method::GET, "/act", p.admin(), &sources[0])).await;
        assert_eq!(response.status(), StatusCode::OK);
        let evicted = p.delegations().len() - base;
        let response = p
            .send(Call::acting(Method::GET, "/act", p.admin(), &sources[100]))
            .await;
        assert_eq!(response.status(), StatusCode::OK);
        let kept = p.delegations().len() - base;
        if p.tokens().drops() != drops && attempt < CACHE_ATTEMPTS {
            continue;
        }
        assert_eq!(full, (101, 100), "at most the bound");
        assert_eq!(evicted, 102, "the evicted source is minted again");
        assert_eq!(kept, 102, "the most recent source is still cached");
        assert_eq!(p.tokens().delegated_len(), 100);
        return;
    }
}

pub(crate) async fn a_pat_source_of_another_user_is_401(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (p, _) = Proxy::acting(pool, connect, &[]).await;
    let member =
        p.f.h
            .user(&p.f.h.b, "member@tenant-b.example.com", "Standard User")
            .await;
    let theirs = p.pat(member, "member's").await;
    for id in [theirs, Uuid::now_v7()] {
        let (status, code, body) = p.refused(Call::with_pat(Method::GET, "/act", p.admin(), id)).await;
        assert_eq!(
            (status, code.as_str()),
            (StatusCode::UNAUTHORIZED, "UNAUTHORIZED"),
            "{body}"
        );
    }
    assert!(p.calls().is_empty());
    assert!(p.delegations().is_empty(), "no token is asked for another user's PAT");
    // The owner's own call goes.
    assert_eq!(
        p.send(Call::with_pat(Method::GET, "/act", member, theirs))
            .await
            .status(),
        StatusCode::OK
    );
}

pub(crate) async fn a_cached_token_shorter_than_the_route_timeout_is_not_reused(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let (p, minting) = Proxy::acting(pool, connect, &[]).await;
    // A 40 s token: more than half its life is left at once, less than `/act-slow`'s 60 s.
    minting.lock().unwrap().expires_in = 40;
    let jti = Uuid::now_v7().to_string();
    for _ in 0..2 {
        let response = p.send(Call::acting(Method::GET, "/act-slow", p.admin(), &jti)).await;
        assert_eq!(response.status(), StatusCode::OK);
    }
    let grants = p.delegations();
    assert_eq!(
        grants.len(),
        2,
        "a token shorter than the route's timeout is not reused"
    );
    assert!(grants.iter().all(|g| g["min_lifetime"] == 60), "{grants:?}");
    // `/act-quick` (5 s) reuses the same 40 s token.
    let other = Uuid::now_v7().to_string();
    for _ in 0..2 {
        let response = p.send(Call::acting(Method::GET, "/act-quick", p.admin(), &other)).await;
        assert_eq!(response.status(), StatusCode::OK);
    }
    assert_eq!(p.delegations().len(), 3, "a token that outlives the route is reused");
    assert_eq!(p.delegations()[2]["min_lifetime"], 5);
}

pub(crate) async fn the_delegated_token_is_redacted(pool: PgPoolOptions, connect: PgConnectOptions) {
    use tracing_subscriber::layer::SubscriberExt as _;
    let (p, minting) = Proxy::acting(pool, connect, &[]).await;
    let admin = p.admin();
    let pat = p.pat(admin, "redacted").await;
    let lines = Lines::default();
    let subscriber = tracing_subscriber::registry().with(lines.clone());
    {
        let _guard = tracing::subscriber::set_default(subscriber);
        let jti = Uuid::now_v7().to_string();
        let call = Call::acting(Method::POST, "/act", admin, &jti).body("application/json", "{}");
        assert_eq!(p.send(call).await.status(), StatusCode::OK);
        assert_eq!(
            p.send(Call::with_pat(Method::GET, "/act", admin, pat)).await.status(),
            StatusCode::OK
        );
        // A refusal logs a `security` line: it holds neither the request nor a token.
        minting.lock().unwrap().refuse = true;
        let other = Uuid::now_v7().to_string();
        assert_eq!(
            p.send(Call::acting(Method::GET, "/act", admin, &other)).await.status(),
            StatusCode::SERVICE_UNAVAILABLE
        );
    }
    let lines = lines.0.lock().unwrap().clone();
    assert!(
        lines.iter().any(|line| line.starts_with("module route call")),
        "the proxy's span was not captured: {lines:?}"
    );
    assert!(
        lines.iter().any(|line| line.contains("module_token.refused")),
        "the refusal's security line was not captured: {lines:?}"
    );
    let assertions: Vec<String> = p.f._identity.requests().iter().filter_map(grant_assertion).collect();
    // The three delegation grants, and any principal grant.
    assert!(assertions.len() >= 3, "{}", assertions.len());
    let calls: Vec<String> = p
        .calls()
        .iter()
        .filter_map(|seen| seen.header("authorization"))
        .collect();
    for line in &lines {
        assert!(
            !line.contains(DELEGATED_CANARY),
            "a delegated token was recorded: {line}"
        );
        assert!(!line.contains(TOKEN_CANARY), "a principal token was recorded: {line}");
        assert!(!line.contains(super::super::module_calls::INTERNAL_TOKEN), "{line}");
        assert!(!line.contains(crate::testing::INTERNAL_TOKEN), "{line}");
        for assertion in &assertions {
            assert!(
                !line.contains(assertion.as_str()),
                "a grant request was recorded: {line}"
            );
        }
        for assertion in &calls {
            let assertion = assertion.strip_prefix("Bearer ").unwrap_or(assertion);
            assert!(!line.contains(assertion), "a call's assertion was recorded: {line}");
        }
    }
}

pub(crate) async fn a_pat_sse_stream_ends_on_its_pid_marker(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (p, _) = Proxy::acting(pool, connect, &[]).await;
    p.script(|_| sse("data: hello\n\n", Some(Duration::from_millis(200))));
    let admin = p.admin();
    let (ended_pat, kept_pat) = (p.pat(admin, "ends").await, p.pat(admin, "stays").await);
    let open = |id: Uuid| {
        let p = &p;
        async move {
            let mut response = p.send(Call::with_pat(Method::GET, "/act-events", admin, id)).await;
            assert_eq!(response.status(), StatusCode::OK);
            let first = tokio::time::timeout(WAIT, response.chunk())
                .await
                .unwrap()
                .unwrap()
                .unwrap();
            assert_eq!(&first[..], b"data: hello\n\n");
            response
        }
    };
    let stream = open(ended_pat).await;
    let mut kept = open(kept_pat).await;
    // Each stream carries a delegated token minted from its PAT.
    let grants = p.delegations();
    assert_eq!(grants.len(), 2);
    assert_eq!(grants[0]["source"]["id"], ended_pat.to_string());
    for seen in p.calls() {
        assert!(seen.header("kn-access-token").unwrap().starts_with(DELEGATED_CANARY));
    }
    // The revoke writes `pid.<id>` in its transaction; the stream ends on it.
    p.revoke_pat(admin, ended_pat).await;
    let took = ended(stream).await;
    assert!(took < Duration::from_secs(5), "pid marker: {took:?}");
    // The other PAT's stream is still open.
    assert!(
        tokio::time::timeout(Duration::from_secs(2), kept.chunk())
            .await
            .unwrap()
            .unwrap()
            .is_some()
    );
}

// -------------------------------------------------------------------------------------------------
// Kn-dev spec p8/07 C4, C6, C11: resource routes.

/// [`acting_routes`] and the resource route `/oauth` (`oauthResource: true`, permission
/// `MANAGE_USERS`, which a Standard User lacks), and `/oauth/setup`, the same with a `title`
/// (kn-dev spec p8/41 R27).
fn resource_routes() -> Value {
    let mut all = acting_routes().as_array().unwrap().clone();
    all.push(route(
        "oauth",
        "/oauth",
        &["GET", "POST"],
        json!({ "auth": "required", "permission": "MANAGE_USERS", "actsFor": "caller", "oauthResource": true }),
    ));
    all.push(route(
        "oauth-setup",
        "/oauth/setup",
        &["GET", "POST"],
        json!({ "auth": "required", "permission": "MANAGE_USERS", "actsFor": "caller", "oauthResource": true,
            "title": "workspace setup" }),
    ));
    Value::Array(all)
}

impl Proxy {
    /// [`Proxy::acting`] with [`resource_routes`].
    async fn resource(pool: PgPoolOptions, connect: PgConnectOptions) -> (Self, Arc<Mutex<Minting>>) {
        Self::acting_on(pool, connect, &[], resource_routes()).await
    }

    /// The resource URI of `target` below the module (kn-dev spec p8/07 C2).
    fn resource_uri(&self, target: &str) -> String {
        kn_routes::module::resource_uri(super::super::module_calls::PUBLIC_BASE, self.f.h.b.slug, MODULE, target)
            .unwrap()
    }

    /// `GET /internal/oauth-resources/{tenant b}?resource=&caller=`.
    async fn oauth_resource(&self, resource: &str, caller: Option<Uuid>) -> (StatusCode, Value) {
        let mut query = url::form_urlencoded::Serializer::new(String::new());
        query.append_pair("resource", resource);
        if let Some(caller) = caller {
            query.append_pair("caller", &caller.to_string());
        }
        let path = format!("/internal/oauth-resources/{}?{}", self.f.h.b.uuid(), query.finish());
        self.f
            .h
            .internal(Method::GET, &path, Some(crate::testing::INTERNAL_TOKEN), None)
            .await
    }
}

/// C6: a resource token of this route (`amr` `app`, `rsrc` its URI) is a delegation source like
/// an access token; the call carries the delegated token.
pub(crate) async fn an_app_source_with_rsrc_mints_a_delegated_token(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (p, _) = Proxy::resource(pool, connect).await;
    let jti = Uuid::now_v7().to_string();
    let uri = p.resource_uri("/oauth");
    let call = Call::app(Method::POST, "/oauth", p.admin(), &jti, Some(uri)).body("application/json", "{}");
    assert_eq!(p.send(call).await.status(), StatusCode::OK);
    let [seen] = p.calls().try_into().unwrap();
    assert!(seen.header("kn-access-token").unwrap().starts_with(DELEGATED_CANARY));
    assert_eq!(claims_of(&seen)["route"]["actsFor"], "caller");
    let [grant] = p.delegations().try_into().unwrap();
    assert_eq!(grant["source"]["type"], "access-token", "{grant}");
    assert_eq!(grant["source"]["jti"], jti, "{grant}");
}

/// C6: an `app` caller on an acting resource route without a resource token's claims is `403`,
/// and nothing is asked or sent.
pub(crate) async fn an_app_source_without_rsrc_is_403(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (p, _) = Proxy::resource(pool, connect).await;
    let jti = Uuid::now_v7().to_string();
    let (status, code, body) = p.refused(Call::app(Method::GET, "/oauth", p.admin(), &jti, None)).await;
    assert_eq!((status, code.as_str()), (StatusCode::FORBIDDEN, "FORBIDDEN"), "{body}");
    assert!(p.calls().is_empty());
    assert!(p.delegations().is_empty());
}

/// C6: a resource token whose `rsrc` names another resource (another route, another tenant's
/// URI, a differently written URI) is `403` on this route. C2 compares by simple string
/// comparison, so an upper-case host and path do not match. The scheme stays as written: the
/// edge signs only C2's lower-case URI, and kn-service refuses any other scheme spelling as a
/// malformed assertion (`401`) before core decides (`assertion::tests::rsrc_needs_app_and_cjti`).
pub(crate) async fn rsrc_of_another_route_is_403(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (p, _) = Proxy::resource(pool, connect).await;
    let jti = Uuid::now_v7().to_string();
    let uri = p.resource_uri("/oauth");
    for other in [
        p.resource_uri("/act"),
        p.resource_uri("/oauth/x"),
        uri.replace(&format!("/{}/", p.f.h.b.slug), "/other/"),
        format!("{uri}/"),
        uri.split_once("://")
            .map(|(scheme, rest)| format!("{scheme}://{}", rest.to_uppercase()))
            .unwrap(),
    ] {
        let (status, code, body) = p
            .refused(Call::app(Method::GET, "/oauth", p.admin(), &jti, Some(other.clone())))
            .await;
        assert_eq!(
            (status, code.as_str()),
            (StatusCode::FORBIDDEN, "FORBIDDEN"),
            "{other}: {body}"
        );
    }
    assert!(p.calls().is_empty());
    assert!(p.delegations().is_empty());
}

/// C6: a resource token on an acting route whose row does not carry `oauthResource` is `403`,
/// even with that route's own URI; an `oidc` caller there is unchanged.
pub(crate) async fn an_app_source_on_an_unflagged_route_is_403(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (p, _) = Proxy::resource(pool, connect).await;
    let jti = Uuid::now_v7().to_string();
    let uri = p.resource_uri("/act");
    let (status, code, body) = p
        .refused(Call::app(Method::GET, "/act", p.admin(), &jti, Some(uri)))
        .await;
    assert_eq!((status, code.as_str()), (StatusCode::FORBIDDEN, "FORBIDDEN"), "{body}");
    assert!(p.calls().is_empty());
    assert!(p.delegations().is_empty());
    let jti = Uuid::now_v7().to_string();
    assert_eq!(
        p.send(Call::acting(Method::GET, "/act", p.admin(), &jti))
            .await
            .status(),
        StatusCode::OK
    );
}

/// C6, C21: the grant request of a resource-token source carries `claims.resource`, the URI core
/// built; an access token's or a PAT's carries none. C4: core's own `401` on the resource route
/// names the route's metadata.
pub(crate) async fn the_grant_request_carries_the_resource(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (p, _) = Proxy::resource(pool, connect).await;
    let uri = p.resource_uri("/oauth");
    let app = Uuid::now_v7().to_string();
    let oidc = Uuid::now_v7().to_string();
    for call in [
        Call::app(Method::GET, "/oauth", p.admin(), &app, Some(uri.clone())),
        Call::acting(Method::GET, "/oauth", p.admin(), &oidc),
    ] {
        assert_eq!(p.send(call).await.status(), StatusCode::OK);
    }
    let [by_app, by_oidc] = p.delegations().try_into().unwrap();
    assert_eq!(by_app["resource"], json!(uri), "{by_app}");
    assert_eq!(by_app["source"]["jti"], app, "{by_app}");
    assert!(by_oidc.get("resource").is_none(), "{by_oidc}");
    assert_eq!(by_oidc["source"]["jti"], oidc, "{by_oidc}");
    // C4: an `oidc` call without the credential's claims is core's `401`; on this route it names
    // the metadata URL, on an unflagged acting route it does not.
    let response = p.send(Call::new(Method::GET, "/oauth", Some(p.admin()))).await;
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    let metadata = format!(
        "{}/.well-known/oauth-protected-resource/{}/modules/{MODULE}/oauth",
        super::super::module_calls::PUBLIC_BASE.trim_end_matches('/'),
        p.f.h.b.slug
    );
    assert_eq!(
        response.headers()["www-authenticate"],
        format!("Bearer resource_metadata=\"{metadata}\", error=\"invalid_token\"").as_str()
    );
    let response = p.send(Call::new(Method::GET, "/act", Some(p.admin()))).await;
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    assert!(response.headers().get("www-authenticate").is_none());
}

/// C11: the internal read answers an active install's flagged route by its URI, trailing slash
/// trimmed, with the install, its principal, the version's name and the route's permission;
/// `callerHolds` is null without `caller`. The token is required.
pub(crate) async fn answers_an_active_flagged_route(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (p, _) = Proxy::resource(pool, connect).await;
    let row = p.f.row(p.install).await.unwrap();
    let uri = p.resource_uri("/oauth");
    for asked in [uri.clone(), format!("{uri}/")] {
        let (status, body) = p.oauth_resource(&asked, None).await;
        assert_eq!(status, StatusCode::OK, "{asked}: {body}");
        assert_eq!(
            body,
            json!({
                "resource": uri,
                "moduleId": MODULE,
                "installId": p.install,
                "principalId": row.principal,
                "title": body["title"].clone(),
                "permission": "MANAGE_USERS",
                "callerHolds": null,
            }),
            "{body}"
        );
        assert!(!body["title"].as_str().unwrap().is_empty());
    }
    // Kn-dev spec p8/41 R27: a route's own title follows the module's.
    let titled = p.resource_uri("/oauth/setup");
    let (status, setup) = p.oauth_resource(&titled, None).await;
    assert_eq!(status, StatusCode::OK, "{setup}");
    let (_, plain) = p.oauth_resource(&uri, None).await;
    assert_eq!(
        setup["title"],
        format!("{}: workspace setup", plain["title"].as_str().unwrap())
    );
    let path = format!(
        "/internal/oauth-resources/{}?resource={}",
        p.f.h.b.uuid(),
        url::form_urlencoded::byte_serialize(uri.as_bytes()).collect::<String>()
    );
    let (status, _) = p.f.h.internal(Method::GET, &path, None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _) = p.f.h.internal(Method::GET, &path, Some("wrong"), None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    // A malformed tenant or query is `400`.
    let (status, _) =
        p.f.h
            .internal(
                Method::GET,
                "/internal/oauth-resources/x?resource=y",
                Some(crate::testing::INTERNAL_TOKEN),
                None,
            )
            .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

/// C11, C13: an unflagged acting route, an unknown module, route or tenant, a URI written
/// otherwise and a disabled install are all `404`.
pub(crate) async fn unflagged_or_disabled_is_404(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (p, _) = Proxy::resource(pool, connect).await;
    let uri = p.resource_uri("/oauth");
    for other in [
        p.resource_uri("/act"),
        p.resource_uri("/plans"),
        p.resource_uri("/oauth/x"),
        uri.replace(MODULE, "acc-unknown"),
        uri.replace(&format!("/{}/", p.f.h.b.slug), "/other/"),
        uri.to_uppercase(),
        format!("{uri}//"),
    ] {
        let (status, body) = p.oauth_resource(&other, None).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{other}: {body}");
    }
    let path = format!(
        "/internal/oauth-resources/{}?resource={}",
        Uuid::now_v7(),
        url::form_urlencoded::byte_serialize(uri.as_bytes()).collect::<String>()
    );
    let (status, _) =
        p.f.h
            .internal(Method::GET, &path, Some(crate::testing::INTERNAL_TOKEN), None)
            .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "an unknown tenant");
    assert_eq!(p.oauth_resource(&uri, None).await.0, StatusCode::OK);
    let (status, body) = p.f.patch_enabled(p.install, false, false).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = p.oauth_resource(&uri, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "a disabled install: {body}");
}

/// C11: `callerHolds` is whether the caller holds `API_ACCESS` and the route's permission now;
/// an unknown caller is `404`.
pub(crate) async fn caller_holds_follows_the_route_permission(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (p, _) = Proxy::resource(pool, connect).await;
    let member =
        p.f.h
            .user(&p.f.h.b, "member@tenant-b.example.com", "Standard User")
            .await;
    let uri = p.resource_uri("/oauth");
    let (status, body) = p.oauth_resource(&uri, Some(p.admin())).await;
    assert_eq!((status, &body["callerHolds"]), (StatusCode::OK, &json!(true)), "{body}");
    let (status, body) = p.oauth_resource(&uri, Some(member)).await;
    assert_eq!(
        (status, &body["callerHolds"]),
        (StatusCode::OK, &json!(false)),
        "{body}"
    );
    let (status, _) = p.oauth_resource(&uri, Some(Uuid::now_v7())).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "an unknown caller");
}

// --- Kn-dev spec p5/01 C22–C28: the install principal's token on an acting route ---

/// What the identity stand-in answers an acting principal grant with: `{PRINCIPAL_CANARY}-{n}`.
const PRINCIPAL_CANARY: &str = "p501-acting-principal-canary";

/// How the stand-in answers an acting principal grant (one with `acting`).
#[derive(Clone, Debug)]
struct ActingMinting {
    expires_in: u64,
    refuse: bool,
    minted: u64,
}

/// [`acting_routes`] and the `principal` ones: `/pay` (30 s) and `/pay-quick` (5 s).
fn principal_routes() -> Value {
    let principal = |extra: Value| {
        let mut route = json!({ "auth": "required", "permission": "MANAGE_USERS", "actsFor": "caller",
            "principal": true });
        if let (Some(route), Some(extra)) = (route.as_object_mut(), extra.as_object()) {
            route.extend(extra.clone());
        }
        route
    };
    let mut all = acting_routes().as_array().unwrap().clone();
    all.extend([
        route("pay", "/pay", &["GET", "POST"], principal(json!({}))),
        route(
            "pay-quick",
            "/pay-quick",
            &["GET"],
            principal(json!({ "timeoutMs": 5000 })),
        ),
    ]);
    Value::Array(all)
}

/// Whether `seen` is a principal grant request with `acting` (kn-dev spec p5/01 C24).
fn is_acting(seen: &Seen) -> bool {
    grant_assertion(seen)
        .and_then(|assertion| kn_jose::jws::decode(&assertion, 16_384).ok())
        .is_some_and(|decoded| {
            decoded.header["typ"] == kn_jose::grant::GRANT_TYP && decoded.claims.contains_key("acting")
        })
}

impl Proxy {
    /// [`Proxy::acting_on`] on [`principal_routes`], the stand-in also answering acting principal
    /// grants as the second handle says.
    async fn principal(
        pool: PgPoolOptions,
        connect: PgConnectOptions,
        settings: &[(&str, &str)],
    ) -> (Self, Arc<Mutex<Minting>>, Arc<Mutex<ActingMinting>>) {
        let (p, minting) = Self::acting_on(pool, connect, settings, principal_routes()).await;
        let acting = Arc::new(Mutex::new(ActingMinting {
            expires_in: 600,
            refuse: false,
            minted: 0,
        }));
        let (delegating, principal) = (minting.clone(), acting.clone());
        *p.f._identity.respond.lock().unwrap() = Some(Arc::new(move |seen: &Seen| {
            if is_acting(seen) {
                let mut acting = principal.lock().unwrap();
                if acting.refuse {
                    let mut answer = Answer::ok(r#"{"error":"invalid_grant"}"#);
                    answer.status = 400;
                    return Some(answer);
                }
                acting.minted += 1;
                return Some(super::super::module_calls::token_answer(
                    &format!("{PRINCIPAL_CANARY}-{}", acting.minted),
                    acting.expires_in,
                ));
            }
            if !is_delegation(seen) {
                return None;
            }
            let mut minting = delegating.lock().unwrap();
            minting.minted += 1;
            let mut answer = super::super::module_calls::token_answer(
                &format!("{DELEGATED_CANARY}-{}", minting.minted),
                minting.expires_in,
            );
            answer.delay = minting.delay;
            Some(answer)
        }));
        (p, minting, acting)
    }

    /// The claims of every acting principal grant request kn-identity received, oldest first.
    fn acting_grants(&self) -> Vec<Value> {
        self.f
            ._identity
            .requests()
            .iter()
            .filter(|seen| is_acting(seen))
            .filter_map(grant_assertion)
            .map(|assertion| Value::Object(kn_jose::jws::decode(&assertion, 16_384).unwrap().claims))
            .collect()
    }

    /// The delegation (`d`) and acting principal (`a`) grant requests in the order kn-identity
    /// received them; plain principal grants (the lifecycle notices') are left out.
    fn grant_order(&self) -> String {
        self.f
            ._identity
            .requests()
            .iter()
            .filter(|seen| grant_assertion(seen).is_some())
            .filter_map(|seen| {
                if is_delegation(seen) {
                    Some('d')
                } else if is_acting(seen) {
                    Some('a')
                } else {
                    None
                }
            })
            .collect()
    }
}

/// C25 (1), (3): a `principal` route's call carries the delegated token as `Kn-Access-Token`
/// (`ath`) and the acting principal token as `Kn-Principal-Token` (`pth`); core minted the
/// delegated token first, then the principal token with `acting` and `max_exp` the delegated
/// token's recorded expiry. The acting token never enters the per-install principal cache.
pub(crate) async fn a_principal_route_sends_both_tokens_bound_by_ath_and_pth(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let (p, _, _) = Proxy::principal(pool, connect, &[]).await;
    let principal = p.f.row(p.install).await.unwrap().principal;
    let jti = Uuid::now_v7().to_string();
    let before = now();
    let cached = p.tokens().len();
    let call = Call::acting(Method::POST, "/pay", p.admin(), &jti).body("application/json", "{}");
    assert_eq!(p.send(call).await.status(), StatusCode::OK);
    let [seen] = p.calls().try_into().unwrap();
    let access = seen.header("kn-access-token").unwrap();
    let acting = seen.header("kn-principal-token").unwrap();
    assert_eq!(access, format!("{DELEGATED_CANARY}-1"));
    assert_eq!(acting, format!("{PRINCIPAL_CANARY}-1"));
    let claims = claims_of(&seen);
    assert_eq!(claims["ath"], kn_jose::sha256_b64url(&access));
    assert_eq!(claims["pth"], kn_jose::sha256_b64url(&acting));
    assert_eq!(claims["route"]["actsFor"], "caller");
    assert_eq!(
        p.grant_order(),
        "da",
        "the delegated token first, then the principal token"
    );
    let [grant] = p.acting_grants().try_into().unwrap();
    assert_eq!(grant["sub"], json!(principal), "{grant}");
    assert_eq!(grant["acting"]["caller"], p.admin().to_string(), "{grant}");
    assert_eq!(grant["acting"]["tenant_module_id"], p.install.to_string(), "{grant}");
    assert_eq!(grant["acting"]["route"], "pay", "{grant}");
    let max_exp = grant["acting"]["max_exp"].as_i64().unwrap();
    assert!(
        (before + 300..=now() + 300).contains(&max_exp),
        "max_exp is the delegated token's recorded expiry: {grant}"
    );
    assert_eq!(
        p.tokens().len(),
        cached,
        "the acting token never enters the install's principal cache"
    );
}

/// C25 (4), C27: an acting route without `principal`, and a route without `actsFor`, carry no
/// principal token and no `pth`; nothing asks for one.
pub(crate) async fn no_principal_token_without_the_declaration(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (p, _, _) = Proxy::principal(pool, connect, &[]).await;
    let jti = Uuid::now_v7().to_string();
    assert_eq!(
        p.send(Call::acting(Method::GET, "/act", p.admin(), &jti))
            .await
            .status(),
        StatusCode::OK
    );
    assert_eq!(
        p.send(Call::new(Method::GET, "/plans", Some(p.admin()))).await.status(),
        StatusCode::OK
    );
    for seen in p.calls() {
        assert!(seen.header("kn-principal-token").is_none(), "{:?}", seen.names());
        assert!(claims_of(&seen).get("pth").is_none());
    }
    assert!(p.acting_grants().is_empty());
}

/// C25 (1), review finding 8: the pair is cached as one entry; a stale principal half is
/// re-minted alone under the entry's flight, and a delegated-only call never re-mints for it;
/// every drop of the entry drops both.
pub(crate) async fn the_pair_is_cached_and_dropped_together(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (p, _, acting) = Proxy::principal(pool, connect, &[]).await;
    p.quiet().await;
    let jti = Uuid::now_v7().to_string();
    for _ in 0..2 {
        assert_eq!(
            p.send(Call::acting(Method::GET, "/pay-quick", p.admin(), &jti))
                .await
                .status(),
            StatusCode::OK
        );
    }
    assert_eq!(p.grant_order(), "da", "the second call took the cached pair");
    // A principal half of 8 s is stale after 4 s: the next principal call re-mints it alone.
    acting.lock().unwrap().expires_in = 8;
    p.tokens().drop_principal(p.admin());
    assert_eq!(
        p.send(Call::acting(Method::GET, "/pay-quick", p.admin(), &jti))
            .await
            .status(),
        StatusCode::OK
    );
    assert_eq!(p.grant_order(), "dada", "a drop dropped both halves");
    tokio::time::sleep(Duration::from_millis(4500)).await;
    assert_eq!(
        p.send(Call::acting(Method::GET, "/act-quick", p.admin(), &jti))
            .await
            .status(),
        StatusCode::OK
    );
    assert_eq!(
        p.grant_order(),
        "dada",
        "a delegated-only call takes the delegated half alone"
    );
    assert_eq!(
        p.send(Call::acting(Method::GET, "/pay-quick", p.admin(), &jti))
            .await
            .status(),
        StatusCode::OK
    );
    assert_eq!(
        p.grant_order(),
        "dadaa",
        "the stale principal half alone was minted again"
    );
    let last = p.calls().pop().unwrap();
    assert_eq!(last.header("kn-access-token").unwrap(), format!("{DELEGATED_CANARY}-2"));
    assert_eq!(
        last.header("kn-principal-token").unwrap(),
        format!("{PRINCIPAL_CANARY}-3")
    );
}

/// Review finding 6: a principal token whose life does not outlive the route's timeout is never
/// sent: the call is `503` and nothing reaches the module.
pub(crate) async fn a_principal_token_too_short_for_the_route_is_not_sent(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let (p, _, acting) = Proxy::principal(pool, connect, &[]).await;
    acting.lock().unwrap().expires_in = 20;
    let jti = Uuid::now_v7().to_string();
    let (status, code, body) = p.refused(Call::acting(Method::GET, "/pay", p.admin(), &jti)).await;
    assert_eq!(
        (status, code.as_str()),
        (StatusCode::SERVICE_UNAVAILABLE, "MODULE_TOKEN_UNAVAILABLE"),
        "{body}"
    );
    assert!(p.calls().is_empty());
    // The 5 s route takes the same token.
    assert_eq!(
        p.send(Call::acting(Method::GET, "/pay-quick", p.admin(), &jti))
            .await
            .status(),
        StatusCode::OK
    );
}

/// C25 (2): a refused acting principal grant fails the call `503` with `Retry-After: 1`, and
/// nothing is sent, not even with the delegated token alone.
pub(crate) async fn a_failed_principal_mint_is_503_and_nothing_is_sent(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (p, _, acting) = Proxy::principal(pool, connect, &[]).await;
    acting.lock().unwrap().refuse = true;
    let jti = Uuid::now_v7().to_string();
    let response = p.send(Call::acting(Method::GET, "/pay", p.admin(), &jti)).await;
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(response.headers()["retry-after"], "1");
    let body: Value = serde_json::from_slice(&response.bytes().await.unwrap()).unwrap();
    assert_eq!(body["errors"][0]["code"], "MODULE_TOKEN_UNAVAILABLE", "{body}");
    assert!(p.calls().is_empty(), "never sent with one token");
    acting.lock().unwrap().refuse = false;
    assert_eq!(
        p.send(Call::acting(Method::GET, "/pay", p.admin(), &jti))
            .await
            .status(),
        StatusCode::OK
    );
}

/// Review finding 7: whether a call carries the principal token comes from the route row read for
/// this call, never from a cached pair.
pub(crate) async fn a_route_that_loses_principal_stops_carrying_it_with_a_cached_pair(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let (p, _, _) = Proxy::principal(pool, connect, &[]).await;
    p.quiet().await;
    let jti = Uuid::now_v7().to_string();
    assert_eq!(
        p.send(Call::acting(Method::GET, "/pay", p.admin(), &jti))
            .await
            .status(),
        StatusCode::OK
    );
    assert!(p.calls()[0].header("kn-principal-token").is_some());
    let mut admin = p.f.h.tdb.admin().await;
    sqlx::query("UPDATE tenant_module_route SET principal = false WHERE tenant_module_id = $1 AND route_key = 'pay'")
        .bind(p.install)
        .execute(&mut admin)
        .await
        .unwrap();
    assert_eq!(
        p.send(Call::acting(Method::GET, "/pay", p.admin(), &jti))
            .await
            .status(),
        StatusCode::OK
    );
    let last = p.calls().pop().unwrap();
    assert!(last.header("kn-principal-token").is_none(), "{:?}", last.names());
    assert!(claims_of(&last).get("pth").is_none());
}

/// C25 (5), review finding 11: a caller's `Kn-Principal-Token` never reaches the module: not on a
/// `principal` route (core's own goes), not on a plain one, not on a `public` one.
pub(crate) async fn kn_principal_token_is_reserved(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (p, _, _) = Proxy::principal(pool, connect, &[]).await;
    let jti = Uuid::now_v7().to_string();
    let forged = "forged-principal-token";
    let call = Call::acting(Method::GET, "/pay", p.admin(), &jti).header("kn-principal-token", forged);
    assert_eq!(p.send(call).await.status(), StatusCode::OK);
    let call = Call::new(Method::GET, "/plans", Some(p.admin())).header("kn-principal-token", forged);
    assert_eq!(p.send(call).await.status(), StatusCode::OK);
    let call = Call::new(Method::POST, "/webhooks/stripe", None)
        .header("kn-principal-token", forged)
        .body("application/json", "{}");
    assert_eq!(p.send(call).await.status(), StatusCode::OK);
    let calls = p.calls();
    assert_eq!(calls.len(), 3);
    assert_eq!(
        calls[0].header("kn-principal-token").unwrap(),
        format!("{PRINCIPAL_CANARY}-1")
    );
    assert!(calls[1].header("kn-principal-token").is_none());
    assert!(calls[2].header("kn-principal-token").is_none());
}

/// Review finding 2: a module answer whose body or headers (`Location` too) carry either token is
/// `502 MODULE_ANSWER_REFUSED`, never passed on.
pub(crate) async fn a_module_answer_reflecting_a_token_is_refused(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (p, _, _) = Proxy::principal(pool, connect, &[]).await;
    let jti = Uuid::now_v7().to_string();
    for case in ["principal-body", "delegated-body", "location"] {
        p.script(move |seen| {
            let principal = seen.header("kn-principal-token").unwrap_or_default();
            let access = seen.header("kn-access-token").unwrap_or_default();
            let raw = match case {
                "principal-body" => http(
                    200,
                    &[("content-type", "application/json")],
                    format!(r#"{{"echo":"{principal}"}}"#).as_bytes(),
                ),
                "delegated-body" => http(
                    200,
                    &[("content-type", "application/json")],
                    format!(r#"{{"echo":"{access}"}}"#).as_bytes(),
                ),
                _ => {
                    let location = format!("https://example.test/?t={principal}");
                    http(302, &[("location", location.as_str())], b"")
                }
            };
            respond(raw)
        });
        let (status, code, body) = p.refused(Call::acting(Method::GET, "/pay", p.admin(), &jti)).await;
        assert_eq!(
            (status, code.as_str()),
            (StatusCode::BAD_GATEWAY, "MODULE_ANSWER_REFUSED"),
            "{case}: {body}"
        );
        assert!(!body.to_string().contains(PRINCIPAL_CANARY), "{case}");
    }
    // An answer without either token passes.
    p.answers(http(200, &[("content-type", "application/json")], b"{\"ok\":true}"));
    assert_eq!(
        p.send(Call::acting(Method::GET, "/pay", p.admin(), &jti))
            .await
            .status(),
        StatusCode::OK
    );
}
