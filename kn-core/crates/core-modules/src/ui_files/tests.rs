use std::sync::atomic::AtomicUsize;
use std::time::Duration;

use axum::body::Body;
use axum::http::Request;
use tower::ServiceExt as _;

use super::*;
use crate::sha256_hex;

const MODULE: &str = "plans";

/// A store of fixed versions and blobs that counts its reads.
#[derive(Default)]
struct Fake {
    versions: Mutex<Vec<IndexedUi>>,
    blobs: Mutex<HashMap<String, Bytes>>,
    loads: AtomicUsize,
    reads: AtomicUsize,
    fail: std::sync::atomic::AtomicBool,
    delay: Option<Duration>,
}

impl UiStore for Fake {
    fn load(&self) -> BoxFuture<'_, Result<Vec<IndexedUi>, StoreError>> {
        Box::pin(async move {
            self.loads.fetch_add(1, AtomicOrdering::SeqCst);
            Ok(self.versions.lock().unwrap().clone())
        })
    }

    fn blob<'a>(&'a self, sha256: &'a str) -> BoxFuture<'a, Result<Option<Bytes>, StoreError>> {
        Box::pin(async move {
            self.reads.fetch_add(1, AtomicOrdering::SeqCst);
            if let Some(delay) = self.delay {
                tokio::time::sleep(delay).await;
            }
            if self.fail.load(AtomicOrdering::SeqCst) {
                return Err(StoreError("the store is down".to_owned()));
            }
            Ok(self.blobs.lock().unwrap().get(sha256).cloned())
        })
    }
}

struct Built {
    store: Arc<Fake>,
    files: UiFiles,
    ui_sha256: String,
    asset_sha256: String,
    manifest: Bytes,
    asset: Bytes,
}

fn sri(bytes: &[u8]) -> String {
    use base64::Engine as _;
    use sha2::Digest as _;
    format!(
        "sha256-{}",
        base64::engine::general_purpose::STANDARD.encode(sha2::Sha256::digest(bytes))
    )
}

/// A registry version of `plans` with one asset, behind a store of `delay` and a cache of `bound`.
async fn built(bound: u64, delay: Option<Duration>) -> Built {
    let asset = Bytes::from_static(b"export const PlanCard = () => null;\n");
    let manifest = Bytes::from(
        serde_json::to_vec(&serde_json::json!({
            "formatVersion": 1,
            "moduleId": MODULE,
            "version": "1.0.0",
            "entry": "assets/remote-entry.js",
            "exposes": {
                "plans.card": {"kind": "block", "module": "./PlanCard"},
                "plans.renew": {"kind": "action", "module": "./Renew"},
            },
            "files": {
                "assets/remote-entry.js": sri(&asset),
                "assets/style.css": sri(b"body{}"),
                "index.html": sri(b"<html>"),
            },
        }))
        .unwrap(),
    );
    let ui_sha256 = sha256_hex(&manifest);
    let asset_sha256 = sha256_hex(&asset);
    let entry = IndexedUi::parse(Uuid::now_v7(), MODULE, "1.0.0", &ui_sha256, &manifest).unwrap();
    let store = Arc::new(Fake {
        delay,
        ..Fake::default()
    });
    store.versions.lock().unwrap().push(entry);
    store.blobs.lock().unwrap().insert(ui_sha256.clone(), manifest.clone());
    store.blobs.lock().unwrap().insert(asset_sha256.clone(), asset.clone());
    let files = UiFiles::new(store.clone(), Arc::new(move || bound));
    files.load().await.unwrap();
    Built {
        store,
        files,
        ui_sha256,
        asset_sha256,
        manifest,
        asset,
    }
}

fn get(path: &str) -> Request<Body> {
    Request::get(path).body(Body::empty()).unwrap()
}

async fn send(files: &UiFiles, request: Request<Body>) -> (StatusCode, HeaderMap, Bytes) {
    let router = axum::Router::new()
        .route(PATH, axum::routing::get(file))
        .route(DIRECTORY_PATH, axum::routing::get(directory))
        .with_state(files.clone());
    let response = router.oneshot(request).await.unwrap();
    let status = response.status();
    let headers = response.headers().clone();
    let body = axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap();
    (status, headers, body)
}

fn url(ui_sha256: &str, file: &str) -> String {
    format!("/ui/modules/{MODULE}/{ui_sha256}/{file}")
}

#[tokio::test]
async fn serves_only_listed_files_of_registry_versions() {
    let b = built(CACHE_BYTES_DEFAULT, None).await;
    let (status, _, body) = send(&b.files, get(&url(&b.ui_sha256, UI_MANIFEST))).await;
    assert_eq!((status, body), (StatusCode::OK, b.manifest.clone()));
    let (status, _, body) = send(&b.files, get(&url(&b.ui_sha256, "assets/remote-entry.js"))).await;
    assert_eq!((status, body), (StatusCode::OK, b.asset.clone()));
    let wrong = "0".repeat(64);
    for path in [
        url(&b.ui_sha256, "assets/other.js"),
        url(&b.ui_sha256, "assets/../x.js"),
        url(&b.ui_sha256, "assets/%2e%2e/remote-entry.js"),
        url(&b.ui_sha256, "index.html"),
        url(&b.ui_sha256, "assets/style.css"),
        url(&wrong, UI_MANIFEST),
        url(&b.ui_sha256.to_uppercase(), UI_MANIFEST),
        format!("/ui/modules/other/{}/{UI_MANIFEST}", b.ui_sha256),
    ] {
        let (status, _, _) = send(&b.files, get(&path)).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{path}");
    }
}

#[tokio::test]
async fn types_come_from_the_closed_table() {
    assert_eq!(content_type(UI_MANIFEST), Some("application/json"));
    assert_eq!(
        content_type("assets/a-1.b_c.js"),
        Some("text/javascript; charset=utf-8")
    );
    for path in [
        "assets/style.css",
        "assets/x.mjs",
        "assets/.js",
        "assets/",
        "assets/a/b.js",
        "assets/../x.js",
        "index.html",
        "x.js",
        "ui-manifest.json.js",
    ] {
        assert_eq!(content_type(path), None, "{path}");
    }
    let b = built(CACHE_BYTES_DEFAULT, None).await;
    let (_, headers, _) = send(&b.files, get(&url(&b.ui_sha256, UI_MANIFEST))).await;
    assert_eq!(headers[header::CONTENT_TYPE], "application/json");
    let (_, headers, _) = send(&b.files, get(&url(&b.ui_sha256, "assets/remote-entry.js"))).await;
    assert_eq!(headers[header::CONTENT_TYPE], "text/javascript; charset=utf-8");
}

#[tokio::test]
async fn immutable_with_etag_and_304() {
    let b = built(CACHE_BYTES_DEFAULT, None).await;
    let path = url(&b.ui_sha256, "assets/remote-entry.js");
    let (status, headers, _) = send(&b.files, get(&path)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers[header::CACHE_CONTROL], IMMUTABLE);
    assert_eq!(headers[header::ETAG], format!("\"{}\"", b.asset_sha256).as_str());
    assert_eq!(headers[header::ACCEPT_RANGES], "none");
    assert_eq!(headers[header::CONTENT_LENGTH], b.asset.len().to_string().as_str());
    let reads = b.store.reads.load(AtomicOrdering::SeqCst);
    for tag in [
        format!("\"{}\"", b.asset_sha256),
        format!("W/\"{}\", \"x\"", b.asset_sha256),
        "*".to_owned(),
    ] {
        let request = Request::get(&path)
            .header(header::IF_NONE_MATCH, tag.as_str())
            .body(Body::empty())
            .unwrap();
        let (status, headers, body) = send(&b.files, request).await;
        assert_eq!(status, StatusCode::NOT_MODIFIED, "{tag}");
        assert!(body.is_empty());
        assert_eq!(headers[header::CACHE_CONTROL], IMMUTABLE);
        assert_eq!(headers[header::ETAG], format!("\"{}\"", b.asset_sha256).as_str());
    }
    assert_eq!(b.store.reads.load(AtomicOrdering::SeqCst), reads, "a 304 reads no blob");
    let request = Request::get(&path)
        .header(header::IF_NONE_MATCH, "\"other\"")
        .body(Body::empty())
        .unwrap();
    assert_eq!(send(&b.files, request).await.0, StatusCode::OK);
}

#[tokio::test]
async fn not_found_is_no_store() {
    let b = built(CACHE_BYTES_DEFAULT, None).await;
    let (status, headers, body) = send(&b.files, get(&url(&b.ui_sha256, "assets/missing.js"))).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(headers[header::CACHE_CONTROL], "no-store");
    assert!(headers.get(header::ETAG).is_none());
    assert!(body.is_empty());
}

#[tokio::test]
async fn a_store_failure_is_503_no_store() {
    let b = built(CACHE_BYTES_DEFAULT, None).await;
    b.store.fail.store(true, AtomicOrdering::SeqCst);
    let (status, headers, body) = send(&b.files, get(&url(&b.ui_sha256, UI_MANIFEST))).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(headers[header::CACHE_CONTROL], "no-store");
    assert_eq!(headers[header::RETRY_AFTER], "5");
    assert!(body.is_empty());
    // Before the startup load, every request is 503 too.
    let unloaded = UiFiles::new(b.store.clone(), Arc::new(|| 0));
    let (status, headers, _) = send(&unloaded, get(&url(&b.ui_sha256, UI_MANIFEST))).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(headers[header::RETRY_AFTER], "5");
}

#[tokio::test]
async fn withdrawn_versions_still_serve() {
    // The index reads withdrawn versions with the rest: a withdrawn version's installs keep their
    // screens (spec p4/01: withdrawal stops new installs only).
    assert_eq!(index_filter().withdrawn, None);
    assert_eq!(index_filter().module_id, None);
    assert_eq!(index_filter().tier, None);
    let b = built(CACHE_BYTES_DEFAULT, None).await;
    assert_eq!(
        send(&b.files, get(&url(&b.ui_sha256, UI_MANIFEST))).await.0,
        StatusCode::OK
    );
}

#[tokio::test]
async fn head_has_no_body() {
    let b = built(CACHE_BYTES_DEFAULT, None).await;
    let request = Request::head(url(&b.ui_sha256, "assets/remote-entry.js"))
        .body(Body::empty())
        .unwrap();
    let (status, headers, body) = send(&b.files, request).await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.is_empty());
    assert_eq!(headers[header::CONTENT_LENGTH], b.asset.len().to_string().as_str());
    assert_eq!(headers[header::ETAG], format!("\"{}\"", b.asset_sha256).as_str());
}

#[tokio::test]
async fn an_unknown_pair_reads_nothing() {
    let b = built(CACHE_BYTES_DEFAULT, None).await;
    for path in [
        url(&"a".repeat(64), UI_MANIFEST),
        url(&b.ui_sha256, "assets/missing.js"),
        format!("/ui/modules/Bad_Id/{}/{UI_MANIFEST}", b.ui_sha256),
    ] {
        assert_eq!(send(&b.files, get(&path)).await.0, StatusCode::NOT_FOUND);
    }
    assert_eq!(b.store.reads.load(AtomicOrdering::SeqCst), 0);
    assert_eq!(b.store.loads.load(AtomicOrdering::SeqCst), 1, "only the startup load");
}

#[tokio::test]
async fn concurrent_misses_share_one_read() {
    let b = built(CACHE_BYTES_DEFAULT, Some(Duration::from_millis(50))).await;
    let (one, two, three) = tokio::join!(
        b.files.bytes(&b.asset_sha256),
        b.files.bytes(&b.asset_sha256),
        b.files.bytes(&b.asset_sha256),
    );
    for read in [one, two, three] {
        assert_eq!(read.unwrap(), Some(b.asset.clone()));
    }
    assert_eq!(b.store.reads.load(AtomicOrdering::SeqCst), 1);
    // A later request is a hit.
    b.files.bytes(&b.asset_sha256).await.unwrap();
    assert_eq!(b.store.reads.load(AtomicOrdering::SeqCst), 1);
}

#[tokio::test]
async fn cache_is_bounded_and_keyed_by_digest() {
    let mut cache = Cache::default();
    cache.put("a", Bytes::from_static(b"aaaa"), 10);
    cache.put("b", Bytes::from_static(b"bbbb"), 10);
    assert!(cache.get("a").is_some(), "a is now the most recently used");
    cache.put("c", Bytes::from_static(b"cccc"), 10);
    assert_eq!(cache.bytes, 8);
    assert!(cache.get("b").is_none(), "the least recently used left first");
    assert!(cache.get("a").is_some() && cache.get("c").is_some());
    cache.put("big", Bytes::from(vec![0; 11]), 10);
    assert!(cache.get("big").is_none(), "a file over the bound is never cached");
    // Keyed by digest: two paths of one blob share one entry.
    let b = built(CACHE_BYTES_DEFAULT, None).await;
    b.files.bytes(&b.asset_sha256).await.unwrap();
    b.files.bytes(&b.asset_sha256).await.unwrap();
    assert_eq!(b.store.reads.load(AtomicOrdering::SeqCst), 1);
    assert_eq!(b.files.cached_bytes(), b.asset.len() as u64);
    // A smaller bound shrinks the cache at the next put.
    let small = built(b.asset.len() as u64, None).await;
    small.files.bytes(&small.asset_sha256).await.unwrap();
    small.files.bytes(&small.ui_sha256).await.unwrap();
    assert!(small.files.cached_bytes() <= small.asset.len() as u64);
}

#[tokio::test]
async fn zero_turns_the_cache_off() {
    let b = built(0, None).await;
    for _ in 0..3 {
        let (status, _, _) = send(&b.files, get(&url(&b.ui_sha256, "assets/remote-entry.js"))).await;
        assert_eq!(status, StatusCode::OK);
    }
    assert_eq!(b.store.reads.load(AtomicOrdering::SeqCst), 3, "each hit reads one blob");
    assert_eq!(b.files.cached_bytes(), 0);
}

#[tokio::test]
async fn metrics_have_no_tenant_or_module_label() {
    for outcome in [
        Outcome::Served,
        Outcome::NotModified,
        Outcome::NotFound,
        Outcome::Unavailable,
    ] {
        let labels = file_labels(outcome);
        let keys: Vec<&str> = labels.iter().map(|kv| kv.key.as_str()).collect();
        assert_eq!(keys, ["outcome"]);
    }
    let names: Vec<&str> = [
        Outcome::Served,
        Outcome::NotModified,
        Outcome::NotFound,
        Outcome::Unavailable,
    ]
    .iter()
    .map(|o| o.as_str())
    .collect();
    assert_eq!(names, ["served", "not_modified", "not_found", "unavailable"]);
}

#[tokio::test]
async fn the_index_holds_only_block_and_action_exposes() {
    let b = built(CACHE_BYTES_DEFAULT, None).await;
    let entries = b.files.entries().unwrap();
    let ui = entries.pair(MODULE, &b.ui_sha256).unwrap();
    assert_eq!(
        ui.exposes,
        BTreeMap::from([
            ("plans.card".to_owned(), ExposeKind::Block),
            ("plans.renew".to_owned(), ExposeKind::Action)
        ])
    );
    assert_eq!(
        ui.files.keys().map(String::as_str).collect::<Vec<_>>(),
        ["assets/remote-entry.js", UI_MANIFEST]
    );
}

/// The version's directory names no file: the route's miss, never another route's refusal.
#[tokio::test]
async fn the_directory_is_a_miss() {
    let b = built(CACHE_BYTES_DEFAULT, None).await;
    let (status, headers, body) = send(&b.files, get(&url(&b.ui_sha256, ""))).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(headers[header::CACHE_CONTROL], "no-store");
    assert!(body.is_empty());
}
