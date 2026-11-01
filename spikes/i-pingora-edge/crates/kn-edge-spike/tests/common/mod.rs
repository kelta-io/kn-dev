#![allow(dead_code)]
//! Test harness: in-process axum upstreams + the edge binary as a child process on random
//! ports, a raw HTTP/1 client (so request targets reach the edge byte-for-byte), JWT minting.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use base64::Engine;
use jsonwebtoken::{Algorithm, EncodingKey, Header, encode};
use p256::ecdsa::SigningKey;
use p256::pkcs8::{EncodePrivateKey, EncodePublicKey, LineEnding};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpSocket, TcpStream};

pub const ACME: &str = "t-acme-0001";
pub const BETA: &str = "t-beta-0002";

pub fn free_port() -> u16 {
    let l = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    l.local_addr().expect("addr").port()
}

pub struct Opts {
    pub proxy_protocol: bool,
    pub untrusted_policy: &'static str,
    pub trusted: Vec<&'static str>,
    pub threads: usize,
}

impl Default for Opts {
    fn default() -> Self {
        Opts {
            proxy_protocol: false,
            untrusted_policy: "direct",
            trusted: vec![],
            threads: 2,
        }
    }
}

pub struct Harness {
    pub dir: tempfile::TempDir,
    pub edge: SocketAddr,
    pub health: SocketAddr,
    pub up: SocketAddr,
    pub up2: SocketAddr,
    pub raw: SocketAddr,
    pub routes_path: PathBuf,
    pub child: Child,
    pub hs_secret: Vec<u8>,
    pub es_private_pem: String,
}

impl Drop for Harness {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub fn routes_json(version: u64, up: SocketAddr, raw: SocketAddr, api_upstream: SocketAddr) -> String {
    serde_json::json!({
        "version": version,
        "tenants": {"acme": ACME, "beta": BETA},
        "domains": {"portal.example.test": "acme"},
        "routes": [
            {"id": "worker", "prefix": "/api/", "upstream": api_upstream.to_string(), "auth": "required"},
            {"id": "public", "prefix": "/api/public/", "upstream": up.to_string(), "auth": "public"},
            {"id": "raw", "prefix": "/api/raw/", "upstream": raw.to_string(), "auth": "public"},
            {"id": "slow", "prefix": "/api/slow", "upstream": up.to_string(), "auth": "public", "read_timeout_ms": 500},
            {"id": "sse", "prefix": "/api/sse", "upstream": up.to_string(), "auth": "public", "kind": "sse"},
            {"id": "ai", "prefix": "/api/ai/", "upstream": up.to_string(), "auth": "required", "kind": "sse"},
            {"id": "h2c", "prefix": "/api/h2/", "upstream": up.to_string(), "auth": "public", "protocol": "h2c"},
            {"id": "upload", "prefix": "/api/upload", "upstream": up.to_string(), "auth": "public"},
            {"id": "download", "prefix": "/api/download", "upstream": up.to_string(), "auth": "public"},
            {"id": "ws-echo", "prefix": "/ws/echo", "upstream": up.to_string(), "auth": "public", "kind": "ws"},
            {"id": "ws-bcast", "prefix": "/ws/broadcast", "upstream": up.to_string(), "auth": "public", "kind": "ws"},
            {"id": "blackhole", "prefix": "/api/blackhole/", "upstream": "192.0.2.1:9", "auth": "public", "connect_timeout_ms": 300}
        ]
    })
    .to_string()
}

impl Harness {
    pub async fn start(o: Opts) -> Harness {
        let up = upstreams::spawn_http("up1").await;
        let up2 = upstreams::spawn_http("up2").await;
        let raw = upstreams::spawn_raw().await;
        let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../out/tmp");
        std::fs::create_dir_all(&base).expect("mkdir");
        let dir = tempfile::Builder::new().prefix("it-").tempdir_in(&base).expect("tmp");

        let hs_secret: Vec<u8> = (0..32u8).map(|i| i.wrapping_mul(37).wrapping_add(11)).collect();
        let sk = SigningKey::random(&mut rand_core::OsRng);
        let es_private_pem = sk.to_pkcs8_pem(LineEnding::LF).expect("pem").to_string();
        let es_public_pem = sk
            .verifying_key()
            .to_public_key_pem(LineEnding::LF)
            .expect("pub pem");

        let edge = SocketAddr::from(([127, 0, 0, 1], free_port()));
        let health = SocketAddr::from(([127, 0, 0, 1], free_port()));
        let routes_path = dir.path().join("routes.json");
        std::fs::write(&routes_path, routes_json(1, up, raw, up)).expect("routes");
        let edge_json = dir.path().join("edge.json");
        std::fs::write(
            &edge_json,
            serde_json::json!({
                "listen": edge.to_string(),
                "health_listen": health.to_string(),
                "trusted_proxies": o.trusted,
                "proxy_protocol": o.proxy_protocol,
                "untrusted_policy": o.untrusted_policy,
                "proxy_header_timeout_ms": 1000,
                "routes_file": routes_path,
                "routes_poll_ms": 100,
                "connect_timeout_ms": 1000,
                "read_timeout_ms": 5000,
                "jwt_keys": [
                    {"kid": "hs-1", "alg": "HS256",
                     "secret_b64": base64::engine::general_purpose::STANDARD.encode(&hs_secret)},
                    {"kid": "es-1", "alg": "ES256", "public_pem": es_public_pem}
                ]
            })
            .to_string(),
        )
        .expect("edge.json");
        let conf = dir.path().join("pingora.yaml");
        std::fs::write(
            &conf,
            format!(
                "---\nversion: 1\nthreads: {}\npid_file: {}\nupgrade_sock: {}\ngrace_period_seconds: 1\ngraceful_shutdown_timeout_seconds: 1\n",
                o.threads,
                dir.path().join("edge.pid").display(),
                dir.path().join("upgrade.sock").display()
            ),
        )
        .expect("conf");
        let log = std::fs::File::create(dir.path().join("edge.log")).expect("log");
        let child = Command::new(env!("CARGO_BIN_EXE_kn-edge-spike"))
            .arg("-c")
            .arg(&conf)
            .env("KN_EDGE_CONFIG", &edge_json)
            .env("RUST_LOG", "info")
            .stdout(Stdio::null())
            .stderr(log)
            .spawn()
            .expect("spawn edge");
        let h = Harness {
            dir,
            edge,
            health,
            up,
            up2,
            raw,
            routes_path,
            child,
            hs_secret,
            es_private_pem,
        };
        h.wait_ready().await;
        h
    }

    pub async fn wait_ready(&self) {
        let deadline = Instant::now() + Duration::from_secs(15);
        while Instant::now() < deadline {
            if let Ok(r) = get(self.health, "/healthz", &[]).await
                && r.status == 200 {
                    return;
                }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("edge not ready; log:\n{}", self.log());
    }

    pub fn log(&self) -> String {
        std::fs::read_to_string(self.dir.path().join("edge.log")).unwrap_or_default()
    }

    pub fn pid(&self) -> u32 {
        self.child.id()
    }

    pub async fn metrics(&self) -> serde_json::Value {
        let r = get(self.health, "/metrics", &[]).await.expect("metrics");
        serde_json::from_slice(&r.body).expect("json")
    }

    pub fn hs_token(&self, claims: serde_json::Value) -> String {
        let mut h = Header::new(Algorithm::HS256);
        h.kid = Some("hs-1".into());
        encode(&h, &claims, &EncodingKey::from_secret(&self.hs_secret)).expect("encode")
    }

    pub fn es_token(&self, claims: serde_json::Value) -> String {
        let mut h = Header::new(Algorithm::ES256);
        h.kid = Some("es-1".into());
        let k = EncodingKey::from_ec_pem(self.es_private_pem.as_bytes()).expect("key");
        encode(&h, &claims, &k).expect("encode")
    }
}

pub fn now_s() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("time")
        .as_secs()
}

pub fn claims(tenant: Option<&str>) -> serde_json::Value {
    let mut c = serde_json::json!({
        "sub": "u-1",
        "email": "alice@example.test",
        "preferred_username": "alice",
        "groups": ["admins", "sales"],
        "iat": now_s(),
        "exp": now_s() + 600,
    });
    if let Some(t) = tenant {
        c["tenant_id"] = serde_json::json!(t);
    }
    c
}

#[derive(Debug)]
pub struct RawResponse {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl RawResponse {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
    pub fn json(&self) -> serde_json::Value {
        serde_json::from_slice(&self.body).unwrap_or_else(|_| {
            panic!("not json: {}", String::from_utf8_lossy(&self.body))
        })
    }
}

/// Parse a complete `Connection: close` HTTP/1.1 response (content-length or chunked).
pub fn parse_response(buf: &[u8]) -> Option<RawResponse> {
    let end = buf.windows(4).position(|w| w == b"\r\n\r\n")?;
    let head = std::str::from_utf8(&buf[..end]).ok()?;
    let mut lines = head.split("\r\n");
    let status: u16 = lines.next()?.split(' ').nth(1)?.parse().ok()?;
    let headers: Vec<(String, String)> = lines
        .filter_map(|l| l.split_once(':'))
        .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
        .collect();
    let rest = &buf[end + 4..];
    let chunked = headers
        .iter()
        .any(|(k, v)| k.eq_ignore_ascii_case("transfer-encoding") && v.contains("chunked"));
    let body = if chunked {
        let mut out = Vec::new();
        let mut p = rest;
        loop {
            let le = p.windows(2).position(|w| w == b"\r\n")?;
            let n = usize::from_str_radix(std::str::from_utf8(&p[..le]).ok()?.trim(), 16).ok()?;
            p = &p[le + 2..];
            if n == 0 {
                break;
            }
            out.extend_from_slice(p.get(..n)?);
            p = &p[n + 2..];
        }
        out
    } else {
        rest.to_vec()
    };
    Some(RawResponse { status, headers, body })
}

pub async fn send_raw_on(mut s: TcpStream, req: &[u8]) -> std::io::Result<RawResponse> {
    s.write_all(req).await?;
    let mut buf = Vec::new();
    tokio::time::timeout(Duration::from_secs(10), s.read_to_end(&mut buf))
        .await
        .map_err(|_| std::io::Error::other("timeout"))??;
    parse_response(&buf).ok_or_else(|| {
        std::io::Error::other(format!("unparseable: {:?}", String::from_utf8_lossy(&buf)))
    })
}

pub async fn send_raw(addr: SocketAddr, req: &[u8]) -> std::io::Result<RawResponse> {
    send_raw_on(TcpStream::connect(addr).await?, req).await
}

pub fn build_get(target: &str, headers: &[(&str, &str)]) -> Vec<u8> {
    let mut r = format!("GET {target} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n");
    for (k, v) in headers {
        r.push_str(&format!("{k}: {v}\r\n"));
    }
    r.push_str("\r\n");
    r.into_bytes()
}

pub async fn get(addr: SocketAddr, target: &str, headers: &[(&str, &str)]) -> std::io::Result<RawResponse> {
    send_raw(addr, &build_get(target, headers)).await
}

/// Connect from a chosen loopback source address (127.0.0.2 = "untrusted" in tests).
pub async fn connect_from(src: [u8; 4], dst: SocketAddr) -> TcpStream {
    let s = TcpSocket::new_v4().expect("socket");
    s.bind(SocketAddr::from((src, 0))).expect("bind src");
    s.connect(dst).await.expect("connect")
}

pub fn vm_kib(pid: u32, field: &str) -> u64 {
    let s = std::fs::read_to_string(format!("/proc/{pid}/status")).unwrap_or_default();
    s.lines()
        .find(|l| l.starts_with(field))
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|v| v.parse().ok())
        .unwrap_or(0)
}
