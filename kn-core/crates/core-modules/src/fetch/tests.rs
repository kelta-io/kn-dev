//! The fetch against a local HTTPS server with the test-only `localhost` certificate (kn-core's
//! `tests/fixtures/`), trusted as an extra CA, and `localhost:<port>` the one allowed host: the
//! shape of the Phase 4 test stacks (spec p4/01 C24).

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use base64::Engine as _;
use kn_egress::{Egress, Policy, Roots};
use rustls_pki_types::pem::PemObject as _;
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpListener;

use super::*;

const CA: &[u8] = include_bytes!("../../../kn-core/tests/fixtures/ca.test-only.pem");
const CERT: &[u8] = include_bytes!("../../../kn-core/tests/fixtures/localhost.test-only.pem");
const KEY: &[u8] = include_bytes!("../../../kn-core/tests/fixtures/localhost-key.test-only.pem");

const ID: &str = "acme-example";
const MANIFEST_PATH: &str = "/acme/1.0.0/kn-module.json";

/// How a route frames its body.
#[derive(Clone, Copy)]
enum Length {
    /// `Content-Length` of the body.
    Declared,
    /// No `Content-Length`: the body ends when the connection closes.
    Close,
    /// `Content-Length` of this many bytes, then no body at all.
    Lie(u64),
}

#[derive(Clone)]
struct Route {
    status: u16,
    headers: Vec<(&'static str, String)>,
    body: Vec<u8>,
    length: Length,
    delay: Duration,
}

impl Route {
    fn json(body: Vec<u8>) -> Self {
        Self {
            status: 200,
            headers: vec![("content-type", "application/json".to_owned())],
            body,
            length: Length::Declared,
            delay: Duration::ZERO,
        }
    }

    fn bytes(body: Vec<u8>) -> Self {
        Self {
            headers: vec![("content-type", "application/octet-stream".to_owned())],
            ..Self::json(body)
        }
    }

    fn header(mut self, name: &'static str, value: &str) -> Self {
        self.headers.retain(|(n, _)| *n != name);
        self.headers.push((name, value.to_owned()));
        self
    }
}

/// The request heads the server read: (path, lower-cased head).
type Log = Arc<Mutex<Vec<(String, String)>>>;

fn acceptor() -> tokio_rustls::TlsAcceptor {
    let certs: Vec<rustls_pki_types::CertificateDer<'static>> = rustls_pki_types::CertificateDer::pem_slice_iter(CERT)
        .collect::<Result<_, _>>()
        .unwrap();
    let key = rustls_pki_types::PrivateKeyDer::from_pem_slice(KEY).unwrap();
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let config = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .unwrap();
    tokio_rustls::TlsAcceptor::from(Arc::new(config))
}

/// Serves `routes` by path, one request per connection; an unknown path is `404`.
async fn serve(routes: HashMap<String, Route>) -> (u16, Log) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let log: Log = Arc::default();
    let seen = log.clone();
    let acceptor = acceptor();
    let routes = Arc::new(routes);
    tokio::spawn(async move {
        loop {
            let Ok((tcp, _)) = listener.accept().await else {
                return;
            };
            let (acceptor, routes, seen) = (acceptor.clone(), routes.clone(), seen.clone());
            tokio::spawn(async move {
                let Ok(mut tls) = acceptor.accept(tcp).await else {
                    return;
                };
                let mut head = Vec::new();
                let mut buf = [0u8; 1024];
                while !head.windows(4).any(|w| w == b"\r\n\r\n") {
                    match tls.read(&mut buf).await {
                        Ok(0) | Err(_) => return,
                        Ok(n) => head.extend_from_slice(&buf[..n]),
                    }
                }
                let head = String::from_utf8_lossy(&head).to_ascii_lowercase();
                let path = head.split_whitespace().nth(1).unwrap_or_default().to_owned();
                seen.lock().unwrap().push((path.clone(), head));
                let route = routes.get(&path).cloned().unwrap_or(Route {
                    status: 404,
                    headers: Vec::new(),
                    body: Vec::new(),
                    length: Length::Declared,
                    delay: Duration::ZERO,
                });
                tokio::time::sleep(route.delay).await;
                let mut answer = format!("HTTP/1.1 {} X\r\nconnection: close\r\n", route.status);
                for (name, value) in &route.headers {
                    answer.push_str(&format!("{name}: {value}\r\n"));
                }
                match route.length {
                    Length::Declared => answer.push_str(&format!("content-length: {}\r\n", route.body.len())),
                    Length::Lie(n) => answer.push_str(&format!("content-length: {n}\r\n")),
                    Length::Close => {}
                }
                answer.push_str("\r\n");
                let _ = tls.write_all(answer.as_bytes()).await;
                if let Length::Lie(_) = route.length {
                    let _ = tls.flush().await;
                    tokio::time::sleep(Duration::from_secs(30)).await;
                    return;
                }
                let _ = tls.write_all(&route.body).await;
                let _ = tls.shutdown().await;
            });
        }
    });
    (port, log)
}

fn fetcher(port: u16) -> Fetcher {
    let roots = Roots::with_extra_pem(CA).unwrap();
    let egress = Arc::new(Egress::new(&roots).unwrap());
    let host = format!("localhost:{port}");
    Fetcher::new(
        egress,
        Arc::new(move || Policy::new(&[443], &[host.as_str()], &[] as &[&str]).ok()),
    )
}

fn limits() -> Limits {
    Limits {
        connect: Duration::from_secs(2),
        timeout: Duration::from_secs(5),
        deadline: Duration::from_secs(10),
        manifest_bytes: 1 << 20,
        package_bytes: 1 << 20,
        package_files: 100,
        ui_file_bytes: 1 << 20,
        ui_bytes: 1 << 20,
        ui_files: 100,
        wasm_component_bytes: 1 << 20,
        version_bytes: 4 << 20,
    }
}

fn hex_of(bytes: &[u8]) -> String {
    crate::sha256_hex(bytes)
}

fn sri(bytes: &[u8]) -> String {
    format!(
        "sha256-{}",
        base64::engine::general_purpose::STANDARD.encode(Sha256::digest(bytes))
    )
}

fn package() -> Vec<u8> {
    let manifest = json!({ "formatVersion": 1, "id": ID, "settingNamespaces": [] }).to_string();
    serde_json::to_vec(&json!({ "formatVersion": 1, "files": [{ "path": "package.json", "content": manifest }] }))
        .unwrap()
}

fn manifest(package: &[u8], extra: Value) -> Vec<u8> {
    let mut document = json!({
        "protocolVersion": 2,
        "id": ID,
        "version": "1.0.0",
        "name": "Example",
        "tier": "tenant",
        "package": { "path": "kn-package.json", "sha256": hex_of(package) }
    });
    for (key, value) in extra.as_object().unwrap() {
        document[key] = value.clone();
    }
    serde_json::to_vec(&document).unwrap()
}

/// The manifest and its package at `/acme/1.0.0/`.
fn version(extra: Value) -> HashMap<String, Route> {
    let package = package();
    HashMap::from([
        (MANIFEST_PATH.to_owned(), Route::json(manifest(&package, extra))),
        ("/acme/1.0.0/kn-package.json".to_owned(), Route::json(package)),
    ])
}

fn url(port: u16) -> Url {
    Url::parse(&format!("https://localhost:{port}{MANIFEST_PATH}")).unwrap()
}

async fn fetch(port: u16, limits: &Limits) -> Result<Fetched, FetchError> {
    fetcher(port)
        .fetch(&url(port), None, Source::Fetched, limits, &BTreeSet::new())
        .await
}

/// kn-protocol's check vectors (spec p4/11): a component of the world, and code the check refuses.
const VECTOR_WRITE: &[u8] = include_bytes!("../../../core-wasm/wit/vectors/write.wasm");
const VECTOR_SOCKETS: &[u8] = include_bytes!("../../../core-wasm/wit/vectors/wasi-sockets.wasm");
const VECTOR_HOOKS_ONLY: &[u8] = include_bytes!("../../../core-wasm/wit/vectors/hooks-only.wasm");
const VECTOR_BUNDLE_IMPORT: &[u8] = include_bytes!("../../../core-wasm/wit/vectors/bundle-with-import.js");

fn failed(error: &FetchError) -> (&str, Reason) {
    match error {
        FetchError::Failed { file, reason } => (file, *reason),
        other => panic!("not a failed request: {other:?}"),
    }
}

/// C10, Annex B 3: every pinned file in order, each digest checked, the UI assets under the UI
/// manifest's directory, and a path two entries name fetched once.
#[tokio::test]
async fn fetches_each_file_once() {
    let asset = b"export const Widget = 1;".to_vec();
    let wasm = VECTOR_WRITE.to_vec();
    let ui = serde_json::to_vec(&json!({
        "name": ID,
        "version": "1.0.0",
        "shared": {},
        "exposes": { "acme-example.widget": { "kind": "block", "file": "assets/w.js", "export": "Widget", "imports": [] } },
        "files": { "assets/w.js": sri(&asset) }
    }))
    .unwrap();
    let component = |key: &str| {
        json!({
            "key": key,
            "path": "wasm/c.wasm",
            "sha256": hex_of(&wasm),
            "world": "kn:extension/write@1.0.0",
            "limits": { "fuel": 1000000, "memoryMiB": 16 }
        })
    };
    let mut routes = version(json!({
        "ui": { "manifest": { "path": "ui/ui-manifest.json", "sha256": hex_of(&ui) } },
        "wasmComponents": [component("a"), component("b")]
    }));
    routes.insert("/acme/1.0.0/ui/ui-manifest.json".into(), Route::json(ui.clone()));
    routes.insert("/acme/1.0.0/ui/assets/w.js".into(), Route::bytes(asset.clone()));
    routes.insert("/acme/1.0.0/wasm/c.wasm".into(), Route::bytes(wasm.clone()));
    let (port, log) = serve(routes).await;

    let fetched = fetch(port, &limits()).await.unwrap();
    let kinds: Vec<Kind> = fetched.files.iter().map(|f| f.kind).collect();
    assert_eq!(
        kinds,
        [
            Kind::Manifest,
            Kind::Package,
            Kind::UiManifest,
            Kind::UiAsset,
            Kind::Wasm,
            Kind::Wasm
        ]
    );
    let paths: Vec<&str> = fetched.files.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(
        paths,
        [
            "kn-module.json",
            "kn-package.json",
            "ui/ui-manifest.json",
            "ui/assets/w.js",
            "wasm/c.wasm",
            "wasm/c.wasm"
        ]
    );
    for file in &fetched.files {
        assert_eq!(file.sha256, hex_of(&file.bytes), "{}", file.path);
    }
    assert_eq!(fetched.digest(Kind::UiManifest), Some(hex_of(&ui).as_str()));
    assert_eq!(fetched.url, url(port).to_string());
    assert_eq!(fetched.manifest.id, ID);
    assert_eq!(fetched.package.package.key(), ID);

    let requested: Vec<String> = log.lock().unwrap().iter().map(|(path, _)| path.clone()).collect();
    assert_eq!(
        requested,
        [
            MANIFEST_PATH,
            "/acme/1.0.0/kn-package.json",
            "/acme/1.0.0/ui/ui-manifest.json",
            "/acme/1.0.0/ui/assets/w.js",
            "/acme/1.0.0/wasm/c.wasm"
        ]
    );
}

/// C12, C19: without `Content-Length`, reading stops at the kind's cap, and the version's budget
/// spans every file.
#[tokio::test]
async fn stops_at_the_cap_without_content_length() {
    let mut routes = version(json!({}));
    for route in routes.values_mut() {
        route.length = Length::Close;
    }
    let (port, _) = serve(routes).await;
    let package_len = package().len();
    let mut capped = limits();
    capped.package_bytes = package_len - 1;
    let error = fetch(port, &capped).await.unwrap_err();
    assert_eq!(failed(&error), ("kn-package.json", Reason::TooLarge));
    assert_eq!(error.code(), "MODULE_FETCH_FAILED");
    assert_eq!(error.reason(), Some("TOO_LARGE"));

    // The manifest's bytes count against modules.version.max-bytes too.
    let mut budget = limits();
    budget.version_bytes = manifest(&package(), json!({})).len() + package_len - 1;
    assert_eq!(
        failed(&fetch(port, &budget).await.unwrap_err()),
        ("kn-package.json", Reason::TooLarge)
    );
    // At the exact size it passes.
    let mut exact = limits();
    exact.package_bytes = package_len;
    assert!(fetch(port, &exact).await.is_ok());
}

/// C12: a declared length over the cap is refused on the head, before any body arrives.
#[tokio::test]
async fn refuses_a_declared_length_over_the_cap_before_the_body() {
    let mut routes = version(json!({}));
    routes.get_mut("/acme/1.0.0/kn-package.json").unwrap().length = Length::Lie(64 << 20);
    let (port, _) = serve(routes).await;
    let started = Instant::now();
    let error = fetch(port, &limits()).await.unwrap_err();
    assert_eq!(failed(&error), ("kn-package.json", Reason::TooLarge));
    assert!(started.elapsed() < Duration::from_secs(3), "{:?}", started.elapsed());
}

/// C12, C13: any `Content-Encoding` but `identity` is refused, and a JSON file must be
/// `application/json`.
#[tokio::test]
async fn refuses_compression() {
    let mut routes = version(json!({}));
    let package = routes.remove("/acme/1.0.0/kn-package.json").unwrap();
    routes.insert(
        "/acme/1.0.0/kn-package.json".into(),
        package.clone().header("content-encoding", "gzip"),
    );
    let (port, _) = serve(routes).await;
    assert_eq!(
        failed(&fetch(port, &limits()).await.unwrap_err()),
        ("kn-package.json", Reason::ContentEncoding)
    );

    let mut routes = version(json!({}));
    routes.insert(
        "/acme/1.0.0/kn-package.json".into(),
        package.clone().header("content-encoding", "identity"),
    );
    let (port, _) = serve(routes).await;
    assert!(fetch(port, &limits()).await.is_ok());

    let mut routes = version(json!({}));
    let manifest = routes.remove(MANIFEST_PATH).unwrap();
    routes.insert(MANIFEST_PATH.into(), manifest.header("content-type", "text/plain"));
    let (port, _) = serve(routes).await;
    let error = fetch(port, &limits()).await.unwrap_err();
    assert_eq!(failed(&error), ("kn-module.json", Reason::ContentType));
    assert_eq!(error.reason(), Some("CONTENT_TYPE"));

    let mut routes = version(json!({}));
    routes.insert(
        "/acme/1.0.0/kn-package.json".into(),
        package.header("content-type", "application/json; charset=utf-8"),
    );
    let (port, _) = serve(routes).await;
    assert!(fetch(port, &limits()).await.is_ok());
}

/// C12, C19: `modules.fetch.deadline-ms` spans every file of the version, and
/// `modules.fetch.timeout-ms` bounds one request.
#[tokio::test]
async fn deadline_spans_all_files() {
    let mut routes = version(json!({}));
    routes.get_mut(MANIFEST_PATH).unwrap().delay = Duration::from_millis(700);
    routes.get_mut("/acme/1.0.0/kn-package.json").unwrap().delay = Duration::from_millis(700);
    let (port, _) = serve(routes).await;
    let mut tight = limits();
    tight.timeout = Duration::from_millis(1_000);
    tight.deadline = Duration::from_millis(1_000);
    let started = Instant::now();
    let error = fetch(port, &tight).await.unwrap_err();
    assert_eq!(failed(&error), ("kn-package.json", Reason::Deadline));
    assert!(
        started.elapsed() < Duration::from_millis(1_800),
        "{:?}",
        started.elapsed()
    );

    // Each request alone fits the deadline once it is longer.
    let mut roomy = tight;
    roomy.deadline = Duration::from_secs(5);
    assert!(fetch(port, &roomy).await.is_ok());

    // One request over the request timeout is TIMEOUT.
    let mut slow = limits();
    slow.timeout = Duration::from_millis(300);
    let error = fetch(port, &slow).await.unwrap_err();
    assert_eq!(failed(&error), ("kn-module.json", Reason::Timeout));
}

/// R4: a redirect is never followed.
#[tokio::test]
async fn no_redirect() {
    let mut routes = version(json!({}));
    routes.insert(
        MANIFEST_PATH.into(),
        Route {
            status: 302,
            headers: vec![("location", "/acme/other/kn-module.json".to_owned())],
            body: Vec::new(),
            length: Length::Declared,
            delay: Duration::ZERO,
        },
    );
    let (port, log) = serve(routes).await;
    let error = fetch(port, &limits()).await.unwrap_err();
    assert_eq!(failed(&error), ("kn-module.json", Reason::Redirect));
    let requested: Vec<String> = log.lock().unwrap().iter().map(|(p, _)| p.clone()).collect();
    assert_eq!(requested, [MANIFEST_PATH]);

    // Another status is STATUS.
    let (port, _) = serve(HashMap::new()).await;
    assert_eq!(
        failed(&fetch(port, &limits()).await.unwrap_err()),
        ("kn-module.json", Reason::Status(404))
    );
}

/// R7: each request is a plain `GET` with `Accept-Encoding: identity`: no credential, cookie,
/// assertion or any other header.
#[tokio::test]
async fn no_ambient_credentials() {
    let (port, log) = serve(version(json!({}))).await;
    fetch(port, &limits()).await.unwrap();
    let log = log.lock().unwrap();
    assert_eq!(log.len(), 2);
    for (path, head) in log.iter() {
        let mut lines = head.lines();
        assert!(lines.next().unwrap().starts_with("get "), "{path}");
        let names: BTreeSet<&str> = lines
            .filter(|line| !line.is_empty())
            .map(|line| line.split(':').next().unwrap().trim())
            .collect();
        assert_eq!(
            names,
            BTreeSet::from(["accept", "accept-encoding", "host", "user-agent"]),
            "{path}"
        );
        assert!(head.contains("accept-encoding: identity\r\n"), "{path}");
        assert!(head.contains("accept: application/json\r\n"), "{path}");
        assert!(head.contains(&format!("user-agent: {AGENT}\r\n")), "{path}");
    }
}

/// C11, C14, C7: a refused destination, a digest that is not the pin, and a registry id fetched by a
/// tenant each fail before anything is returned (the callers store nothing: kn-core
/// `api::nothing_stored_on_any_failure`).
#[tokio::test]
async fn nothing_stored_on_any_failure() {
    let package = package();
    let (port, log) = serve(version(json!({}))).await;
    let blocked = Fetcher::new(
        Arc::new(Egress::new(&Roots::with_extra_pem(CA).unwrap()).unwrap()),
        Arc::new(|| None),
    );
    let error = blocked
        .fetch(&url(port), None, Source::Fetched, &limits(), &BTreeSet::new())
        .await
        .unwrap_err();
    assert_eq!(error, FetchError::Blocked);
    let unlisted = Fetcher::new(
        Arc::new(Egress::new(&Roots::with_extra_pem(CA).unwrap()).unwrap()),
        Arc::new(|| Policy::new(&[443], &[] as &[&str], &["127.0.0.0/8"]).ok()),
    );
    let error = unlisted
        .fetch(&url(port), None, Source::Fetched, &limits(), &BTreeSet::new())
        .await
        .unwrap_err();
    assert_eq!(error.code(), "DESTINATION_BLOCKED");
    assert!(log.lock().unwrap().is_empty(), "a blocked fetch sends nothing");

    // The caller's pin of the manifest.
    let error = fetcher(port)
        .fetch(
            &url(port),
            Some(&"0".repeat(64)),
            Source::Fetched,
            &limits(),
            &BTreeSet::new(),
        )
        .await
        .unwrap_err();
    assert!(
        matches!(&error, FetchError::Digest { file, pinned: true, .. } if file == "kn-module.json"),
        "{error:?}"
    );
    let manifest_sha = hex_of(&manifest(&package, json!({})));
    assert!(
        fetcher(port)
            .fetch(
                &url(port),
                Some(&manifest_sha),
                Source::Fetched,
                &limits(),
                &BTreeSet::new()
            )
            .await
            .is_ok()
    );

    // The manifest's pin of the package.
    let mut routes = version(json!({}));
    routes.insert("/acme/1.0.0/kn-package.json".into(), Route::json(b"{}".to_vec()));
    let (port, _) = serve(routes).await;
    let error = fetch(port, &limits()).await.unwrap_err();
    assert!(
        matches!(&error, FetchError::Digest { file, pinned: false, expected, .. } if file == "kn-package.json" && *expected == hex_of(&package)),
        "{error:?}"
    );
    assert_eq!(error.code(), "MODULE_DIGEST_MISMATCH");

    // A registry id: refused on a tenant fetch, allowed for the operator's registration.
    let (port, _) = serve(version(json!({}))).await;
    let reserved = BTreeSet::from([ID.to_owned()]);
    let error = fetcher(port)
        .fetch(&url(port), None, Source::Fetched, &limits(), &reserved)
        .await
        .unwrap_err();
    assert_eq!(error, FetchError::Manifest(vec![manifest::Problem::IdReserved]));
    assert!(
        fetcher(port)
            .fetch(&url(port), None, Source::Registered, &limits(), &reserved)
            .await
            .is_ok()
    );

    // An invalid package document.
    let bad = serde_json::to_vec(&json!({ "formatVersion": 1, "files": [] })).unwrap();
    let mut routes = HashMap::new();
    routes.insert(MANIFEST_PATH.to_owned(), Route::json(manifest(&bad, json!({}))));
    routes.insert("/acme/1.0.0/kn-package.json".to_owned(), Route::json(bad));
    let (port, _) = serve(routes).await;
    let error = fetch(port, &limits()).await.unwrap_err();
    assert_eq!(error.code(), "INVALID_PACKAGE");
}

/// C12: `modules.fetch.max-concurrent` slots per process; the limit is read at each take, and a
/// taken slot is given back when dropped. A refused take is the API's `503` with `Retry-After`
/// (`crate::api::tests::no_slot_is_503_with_retry_after`).
#[test]
fn concurrent_slots_answer_503_with_retry_after() {
    let slots = Slots::default();
    let a = slots.take(2).unwrap();
    let b = slots.take(2).unwrap();
    assert!(slots.take(2).is_none());
    assert_eq!(slots.taken(), 2);
    drop(a);
    assert_eq!(slots.taken(), 1);
    // A lowered limit applies to the next take.
    assert!(slots.take(1).is_none());
    let c = slots.take(3).unwrap();
    assert_eq!(slots.taken(), 2);
    drop((b, c));
    assert_eq!(slots.taken(), 0);
}

/// C14: the URL a caller may give.
#[test]
fn urls_are_https_without_query_or_userinfo() {
    assert!(parse_url("https://modules.example.com/acme/1.0.0/kn-module.json").is_some());
    for bad in [
        "http://modules.example.com/kn-module.json",
        "https://user:pw@modules.example.com/kn-module.json",
        "https://modules.example.com/kn-module.json?x=1",
        "https://modules.example.com/kn-module.json#x",
        "https://modules.example.com/",
        "https://modules.example.com/a b.json",
        "not a url",
    ] {
        assert!(parse_url(bad).is_none(), "{bad}");
    }
    let long = format!("https://modules.example.com/{}.json", "a".repeat(MAX_URL));
    assert!(parse_url(&long).is_none());
}

fn package_with(files: &[(&str, String)]) -> Vec<u8> {
    let manifest = json!({ "formatVersion": 1, "id": ID, "settingNamespaces": [] }).to_string();
    let mut list = vec![json!({ "path": "package.json", "content": manifest })];
    list.extend(
        files
            .iter()
            .map(|(path, content)| json!({ "path": path, "content": content })),
    );
    serde_json::to_vec(&json!({ "formatVersion": 1, "files": list })).unwrap()
}

fn version_with(package: Vec<u8>, extra: Value) -> HashMap<String, Route> {
    HashMap::from([
        (MANIFEST_PATH.to_owned(), Route::json(manifest(&package, extra))),
        ("/acme/1.0.0/kn-package.json".to_owned(), Route::json(package)),
    ])
}

fn routes_file(routes: Value) -> String {
    json!({ "formatVersion": 1, "routes": routes }).to_string()
}

fn package_problem(error: FetchError) -> (String, package::Problem) {
    match error {
        FetchError::Package { file, problem } => (file, problem),
        other => panic!("not a package problem: {other:?}"),
    }
}

/// Spec p4/06 C2: a fetched version's `module-routes.json` must pass kn-routes' checks, else
/// `INVALID_PACKAGE` `ROUTES` with the package document's path, the entry and a pointer into it.
#[tokio::test]
async fn invalid_module_routes_is_invalid_package_routes() {
    let base = json!({ "baseUrl": "https://modules.example.com/acme" });
    let good = routes_file(json!([
        {"key": "plans", "path": "/plans", "methods": ["GET"], "auth": "required", "permission": "API_ACCESS"},
        {"key": "hook", "path": "/hooks/stripe", "methods": ["POST"], "auth": "public"},
    ]));
    let (port, _) = serve(version_with(
        package_with(&[("module-routes.json", good)]),
        base.clone(),
    ))
    .await;
    let fetched = fetch(port, &limits()).await.unwrap();
    assert_eq!(fetched.package.routes.unwrap().routes.len(), 2);

    for (name, routes, pointer) in [
        (
            "a required route without a permission",
            json!([{"key": "plans", "path": "/plans", "methods": ["GET"], "auth": "required"}]),
            "/routes/0",
        ),
        (
            "a public sse route",
            json!([
                {"key": "ok", "path": "/ok", "methods": ["GET"], "auth": "public"},
                {"key": "events", "path": "/events", "methods": ["GET"], "auth": "public", "kind": "sse"},
            ]),
            "/routes/1",
        ),
        (
            "a member the file does not declare",
            json!([{"key": "plans", "path": "/plans", "methods": ["GET"], "auth": "public", "cors": "edge"}]),
            "/routes/0",
        ),
    ] {
        let (port, _) = serve(version_with(
            package_with(&[("module-routes.json", routes_file(routes))]),
            base.clone(),
        ))
        .await;
        let error = fetch(port, &limits()).await.unwrap_err();
        assert_eq!(error.code(), "INVALID_PACKAGE", "{name}");
        let (file, problem) = package_problem(error);
        assert_eq!(file, "kn-package.json", "{name}: meta.file is the package document");
        assert_eq!(problem.code(), "ROUTES", "{name}");
        assert_eq!(problem.entry(), Some("module-routes.json"), "{name}");
        assert!(problem.pointer().unwrap().starts_with(pointer), "{name}: {problem:?}");
        assert!(problem.constraint().is_some(), "{name}");
    }
    // A file that is not JSON has no entry to point at.
    let (port, _) = serve(version_with(
        package_with(&[("module-routes.json", "{".to_owned())]),
        base,
    ))
    .await;
    let (_, problem) = package_problem(fetch(port, &limits()).await.unwrap_err());
    assert_eq!((problem.code(), problem.pointer()), ("ROUTES", Some("")));
}

/// Spec p4/06 C2: an install without a base URL is `active` at once, and core would have no
/// module to call, so a version with routes and no `baseUrl` is `ROUTES` with no pointer.
#[tokio::test]
async fn routes_need_a_base_url() {
    let routes = routes_file(json!([{"key": "hook", "path": "/hook", "methods": ["POST"], "auth": "public"}]));
    let (port, _) = serve(version_with(package_with(&[("module-routes.json", routes)]), json!({}))).await;
    let (file, problem) = package_problem(fetch(port, &limits()).await.unwrap_err());
    assert_eq!(file, "kn-package.json");
    assert_eq!(problem.code(), "ROUTES");
    assert_eq!(problem.entry(), Some("module-routes.json"));
    assert_eq!(problem.pointer(), None);
    assert_eq!(problem.detail(), "Routes need a base URL");
}

/// Spec p4/06 C2: the edge's files are the distribution's. A fetched or registered version that
/// holds one is `PLATFORM_CONTENT_NOT_ALLOWED` at that file, whatever its tier.
#[tokio::test]
async fn routes_json_and_route_policies_are_platform_content_in_any_fetched_version() {
    for (source, tier) in [
        (Source::Fetched, "tenant"),
        (Source::Registered, "tenant"),
        (Source::Registered, "platform"),
    ] {
        for (path, content) in [
            (
                "routes.json",
                json!({"formatVersion": 1, "owner": ID, "routes": []}).to_string(),
            ),
            ("route-policies.cedar", String::new()),
        ] {
            let (port, _) = serve(version_with(package_with(&[(path, content)]), json!({ "tier": tier }))).await;
            let error = fetcher(port)
                .fetch(&url(port), None, source, &limits(), &BTreeSet::new())
                .await
                .unwrap_err();
            assert_eq!(error.code(), "INVALID_PACKAGE", "{source:?} {tier} {path}");
            let (_, problem) = package_problem(error);
            assert_eq!(
                problem.code(),
                "PLATFORM_CONTENT_NOT_ALLOWED",
                "{source:?} {tier} {path}"
            );
            assert_eq!(problem.entry(), Some(path), "{source:?} {tier} {path}");
        }
    }
}

/// Spec p4/11 → Install checks: code the sandbox's check refuses is `INVALID_WASM_COMPONENT` with
/// the check code, right after its digest, and the fetch answers no version to store.
#[tokio::test]
async fn a_refused_component_stores_nothing() {
    // The code, its manifest `type`, the check code and text of its detail.
    type Case = (&'static [u8], Option<&'static str>, &'static str, &'static str);
    let world = "kn:extension/write@1.0.0";
    let cases: [Case; 5] = [
        (
            b"\0asm\x01\0\0\0",
            None,
            "WASM_COMPONENT_INVALID",
            "a core WebAssembly module",
        ),
        (
            VECTOR_SOCKETS,
            None,
            "WASM_IMPORT_NOT_ALLOWED",
            "wasi:sockets/tcp-create-socket@0.2.0",
        ),
        (VECTOR_HOOKS_ONLY, None, "WASM_WORLD_MISMATCH", "validators"),
        (
            VECTOR_BUNDLE_IMPORT,
            Some("javascript"),
            "WASM_COMPONENT_INVALID",
            "without 'import'",
        ),
        // A component is never taken for a bundle, whatever its bytes: the manifest says.
        (VECTOR_WRITE, Some("javascript"), "WASM_COMPONENT_INVALID", "UTF-8"),
    ];
    for (code, kind, problem, detail) in cases {
        let mut component =
            json!({ "key": "checks", "path": "wasm/checks.wasm", "sha256": hex_of(code), "world": world });
        if let Some(kind) = kind {
            component["type"] = json!(kind);
        }
        let mut routes = version(json!({ "wasmComponents": [component] }));
        routes.insert("/acme/1.0.0/wasm/checks.wasm".into(), Route::bytes(code.to_vec()));
        let (port, log) = serve(routes).await;
        let error = fetch(port, &limits()).await.unwrap_err();
        assert_eq!(error.code(), "INVALID_WASM_COMPONENT");
        match &error {
            FetchError::Wasm { file, problem: refusal } => {
                assert_eq!(file, "wasm/checks.wasm");
                assert_eq!(refusal.code.as_str(), problem);
                assert!(refusal.detail.contains(detail), "{}", refusal.detail);
            }
            other => panic!("not a refused component: {other:?}"),
        }
        // The component was fetched and its digest passed; the refusal came after.
        assert!(
            log.lock()
                .unwrap()
                .iter()
                .any(|(path, _)| path.ends_with("/wasm/checks.wasm"))
        );
    }
    // A wrong digest is still slice 01's own answer, before any check.
    let mut routes = version(json!({ "wasmComponents": [{
        "key": "checks", "path": "wasm/checks.wasm", "sha256": hex_of(VECTOR_WRITE), "world": "kn:extension/write@1.0.0"
    }] }));
    routes.insert(
        "/acme/1.0.0/wasm/checks.wasm".into(),
        Route::bytes(VECTOR_SOCKETS.to_vec()),
    );
    let (port, _) = serve(routes).await;
    assert_eq!(
        fetch(port, &limits()).await.unwrap_err().code(),
        "MODULE_DIGEST_MISMATCH"
    );
}
