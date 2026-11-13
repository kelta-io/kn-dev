use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use super::*;
use crate::sha256_hex;

const MODULE: &str = "acc-example";
const ORIGIN: &str = "https://kelta-modules.example";

/// One install row of the fake store, with the status the SQL filters on.
#[derive(Clone)]
struct Row {
    tenant: TenantId,
    status: &'static str,
    install: StoredInstall,
}

/// A store of fixed tenants, installs and blobs that counts its reads.
#[derive(Default)]
struct Fake {
    tenants: Mutex<Vec<(TenantId, String)>>,
    rows: Mutex<Vec<Row>>,
    blobs: Mutex<HashMap<String, Bytes>>,
    loads: AtomicUsize,
    reads: AtomicUsize,
    fail: AtomicBool,
}

impl IsolatedStore for Fake {
    fn ready(&self) -> bool {
        true
    }

    fn tenants(&self) -> Vec<(TenantId, String)> {
        self.tenants.lock().unwrap().clone()
    }

    fn load(&self, tenant: TenantId) -> BoxFuture<'_, Result<Option<Loaded>, StoreError>> {
        Box::pin(async move {
            self.loads.fetch_add(1, Ordering::SeqCst);
            let Some(slug) = self.tenants().into_iter().find(|(id, _)| *id == tenant).map(|(_, s)| s) else {
                return Ok(None);
            };
            // The SQL's filter: installs that may run.
            let installs = self
                .rows
                .lock()
                .unwrap()
                .iter()
                .filter(|row| row.tenant == tenant && matches!(row.status, "active" | "pending"))
                .map(|row| row.install.clone())
                .collect();
            Ok(Some((slug, installs)))
        })
    }

    fn blob(&self, _tenant: TenantId, sha256: String) -> BoxFuture<'static, Result<Option<Bytes>, StoreError>> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        let result = if self.fail.load(Ordering::SeqCst) {
            Err(StoreError("the store is down".to_owned()))
        } else {
            Ok(self.blobs.lock().unwrap().get(&sha256).cloned())
        };
        Box::pin(async move { result })
    }
}

fn sri(bytes: &[u8]) -> String {
    use base64::Engine as _;
    use sha2::Digest as _;
    format!(
        "sha256-{}",
        base64::engine::general_purpose::STANDARD.encode(sha2::Sha256::digest(bytes))
    )
}

fn tenant_id() -> TenantId {
    TenantId::from_uuid(Uuid::now_v7()).unwrap()
}

/// One version of `acc-example`: a block, an action and two assets.
struct Version {
    install: StoredInstall,
    asset: Bytes,
    asset_sha256: String,
}

fn version(marker: &str) -> Version {
    let asset = Bytes::from(format!("export const Chart = () => null; // {marker}\n"));
    let chunk = Bytes::from_static(b"export const x = 1;\n");
    let manifest = serde_json::json!({
        "name": MODULE,
        "version": "1.0.0",
        "shared": {},
        "exposes": {
            "acc-example.chart": {"kind": "block", "file": "assets/chart.js", "export": "Chart", "imports": []},
            "acc-example.renew": {"kind": "action", "file": "assets/chunk.js", "export": "Renew", "imports": []},
        },
        "files": {
            "assets/chart.js": sri(&asset),
            "assets/chunk.js": sri(&chunk),
        },
    });
    let manifest = Bytes::from(serde_json::to_vec(&manifest).unwrap());
    Version {
        install: StoredInstall {
            install_id: Uuid::now_v7(),
            version_id: Uuid::now_v7(),
            module_id: MODULE.to_owned(),
            ui_sha256: sha256_hex(&manifest),
            manifest,
        },
        asset_sha256: sha256_hex(&asset),
        asset,
    }
}

struct Built {
    store: Arc<Fake>,
    ui: IsolatedUi,
    on: Arc<AtomicBool>,
    tenant: TenantId,
    other: TenantId,
    v: Version,
}

async fn built() -> Built {
    let store = Arc::new(Fake::default());
    let (tenant, other) = (tenant_id(), tenant_id());
    store
        .tenants
        .lock()
        .unwrap()
        .extend([(tenant, "acme".to_owned()), (other, "globex".to_owned())]);
    let v = version("acme");
    store
        .blobs
        .lock()
        .unwrap()
        .insert(v.asset_sha256.clone(), v.asset.clone());
    store.rows.lock().unwrap().push(Row {
        tenant,
        status: "active",
        install: v.install.clone(),
    });
    let on = Arc::new(AtomicBool::new(true));
    let flag = on.clone();
    let origin: OriginSource = Arc::new(move || flag.load(Ordering::SeqCst).then(|| ORIGIN.to_owned()));
    let files = UiFiles::new(Arc::new(NoRegistry), Arc::new(|| crate::ui_files::CACHE_BYTES_DEFAULT));
    let ui = IsolatedUi::new(store.clone(), files, origin);
    ui.load().await.unwrap();
    Built {
        store,
        ui,
        on,
        tenant,
        other,
        v,
    }
}

/// The registry's store: never read by the isolated route.
struct NoRegistry;

impl crate::ui_files::UiStore for NoRegistry {
    fn load(&self) -> BoxFuture<'_, Result<Vec<crate::ui_files::IndexedUi>, StoreError>> {
        Box::pin(async { Ok(Vec::new()) })
    }

    fn blob<'a>(&'a self, _sha256: &'a str) -> BoxFuture<'a, Result<Option<Bytes>, StoreError>> {
        Box::pin(async { panic!("the isolated route read the registry") })
    }
}

fn path(slug: &str, ui_sha256: &str, file: &str) -> String {
    format!("/{slug}/module-ui/{MODULE}/{ui_sha256}/{file}")
}

async fn send(
    ui: &IsolatedUi,
    tenant: TenantId,
    slug: &str,
    path: &str,
    headers: HeaderMap,
) -> (StatusCode, HeaderMap, Bytes) {
    let response = ui.answer_path(tenant, slug, path, &headers).await;
    let status = response.status();
    let headers = response.headers().clone();
    let body = axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap();
    (status, headers, body)
}

async fn get(b: &Built, file: &str) -> (StatusCode, HeaderMap, Bytes) {
    send(
        &b.ui,
        b.tenant,
        "acme",
        &path("acme", &b.v.install.ui_sha256, file),
        HeaderMap::new(),
    )
    .await
}

const FRAME: &str = "frames/acc-example.chart.html";

#[tokio::test]
async fn serves_only_installed_runnable_tenant_versions() {
    let b = built().await;
    let pending = version("pending");
    let mut rows = vec![Row {
        tenant: b.tenant,
        status: "pending",
        install: pending.install.clone(),
    }];
    let mut refused = Vec::new();
    for status in ["disabled", "failed", "uninstalling"] {
        let v = version(status);
        refused.push(v.install.ui_sha256.clone());
        rows.push(Row {
            tenant: b.tenant,
            status,
            install: v.install,
        });
    }
    // Another tenant's install.
    let theirs = version("globex");
    rows.push(Row {
        tenant: b.other,
        status: "active",
        install: theirs.install.clone(),
    });
    b.store.rows.lock().unwrap().extend(rows);
    let ui = IsolatedUi::new(b.store.clone(), b.ui.inner.files.clone(), b.ui.inner.origin.clone());
    ui.load().await.unwrap();
    let frame = |sha: &str| path("acme", sha, FRAME);
    let ok = |sha: &str| {
        let path = frame(sha);
        let ui = ui.clone();
        let tenant = b.tenant;
        async move { send(&ui, tenant, "acme", &path, HeaderMap::new()).await }
    };
    assert_eq!(ok(&b.v.install.ui_sha256).await.0, StatusCode::OK, "active");
    assert_eq!(ok(&pending.install.ui_sha256).await.0, StatusCode::OK, "pending");
    for sha in &refused {
        assert_eq!(ok(sha).await.0, StatusCode::NOT_FOUND, "{sha}");
    }
    // Stored but not installed, and a registered version's digest: never in the index.
    assert_eq!(ok(&"a".repeat(64)).await.0, StatusCode::NOT_FOUND);
    // Another tenant's version is not served to this tenant, and this tenant's not to it.
    assert_eq!(ok(&theirs.install.ui_sha256).await.0, StatusCode::NOT_FOUND);
    let (status, _, _) = send(
        &ui,
        b.other,
        "globex",
        &path("globex", &b.v.install.ui_sha256, FRAME),
        HeaderMap::new(),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    // The path's slug must be the asserted tenant's.
    let (status, _, _) = send(
        &ui,
        b.tenant,
        "acme",
        &path("globex", &b.v.install.ui_sha256, FRAME),
        HeaderMap::new(),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _, _) = send(
        &ui,
        b.other,
        "globex",
        &path("globex", &theirs.install.ui_sha256, FRAME),
        HeaderMap::new(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn serves_only_listed_files_and_frames() {
    let b = built().await;
    assert_eq!(get(&b, "assets/chart.js").await.0, StatusCode::OK);
    assert_eq!(get(&b, FRAME).await.0, StatusCode::OK);
    for file in [
        "assets/../assets/chart.js",
        "assets/%2e%2e/assets/chart.js",
        "assets%2fchart.js",
        "assets/chart%2ejs",
        "frames%2facc-example.chart.html",
        "ui-manifest.json",
        "index.html",
        "frames/acc-example.other.html",
        // An action is not a frame.
        "frames/acc-example.renew.html",
        "frames/acc-example.chart",
        "assets/nested/chart.js",
        "assets/CHART.js",
        "",
    ] {
        assert_eq!(get(&b, file).await.0, StatusCode::NOT_FOUND, "{file:?}");
    }
    // A version whose manifest pins a path off the grammar is not indexed at all.
    let mut odd = version("odd");
    let mut manifest: Value = serde_json::from_slice(&odd.install.manifest).unwrap();
    manifest["files"]["assets/style.css"] = Value::String(sri(b"body{}"));
    odd.install.manifest = Bytes::from(serde_json::to_vec(&manifest).unwrap());
    assert!(IsolatedVersion::parse("acme", &odd.install).is_none());
}

#[tokio::test]
async fn allow_origin_on_every_answer() {
    let b = built().await;
    let etag = format!("\"{}\"", b.v.asset_sha256);
    let mut matching = HeaderMap::new();
    matching.insert(header::IF_NONE_MATCH, HeaderValue::from_str(&etag).unwrap());
    let answers = [
        get(&b, "assets/chart.js").await,
        get(&b, FRAME).await,
        send(
            &b.ui,
            b.tenant,
            "acme",
            &path("acme", &b.v.install.ui_sha256, "assets/chart.js"),
            matching,
        )
        .await,
        get(&b, "assets/missing.js").await,
    ];
    let statuses: Vec<StatusCode> = answers.iter().map(|a| a.0).collect();
    assert_eq!(
        statuses,
        [
            StatusCode::OK,
            StatusCode::OK,
            StatusCode::NOT_MODIFIED,
            StatusCode::NOT_FOUND
        ]
    );
    for (status, headers, _) in &answers {
        assert_eq!(headers[header::ACCESS_CONTROL_ALLOW_ORIGIN], "*", "{status}");
        assert!(headers.get(header::ACCESS_CONTROL_ALLOW_CREDENTIALS).is_none());
    }
    b.store.fail.store(true, Ordering::SeqCst);
    let ui = IsolatedUi::new(b.store.clone(), b.ui.inner.files.clone(), b.ui.inner.origin.clone());
    ui.load().await.unwrap();
    let (status, headers, _) = send(
        &ui,
        b.tenant,
        "acme",
        &path("acme", &b.v.install.ui_sha256, "assets/chunk.js"),
        HeaderMap::new(),
    )
    .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(headers[header::ACCESS_CONTROL_ALLOW_ORIGIN], "*");
}

#[tokio::test]
async fn documents_no_cache_assets_immutable() {
    let b = built().await;
    let (status, headers, body) = get(&b, FRAME).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers[header::CONTENT_TYPE], HTML);
    assert_eq!(headers[header::CACHE_CONTROL], "no-cache");
    assert_eq!(headers[header::CONTENT_LENGTH], body.len().to_string().as_str());
    assert!(headers.get(header::CONTENT_ENCODING).is_none());
    let document = std::str::from_utf8(&body).unwrap();
    assert!(document.starts_with("<!doctype html>"));
    assert!(document.contains(&format!(
        "/acme/module-ui/{MODULE}/{}/assets/chart.js",
        b.v.install.ui_sha256
    )));
    // The header the edge fills `{scriptHashes}` from: the hash of the import map's text.
    let IsolatedFile::Frame(frame) =
        b.ui.lookup(b.tenant, "acme", MODULE, &b.v.install.ui_sha256, FRAME)
            .found()
    else {
        panic!("the frame is indexed");
    };
    assert_eq!(headers[SCRIPT_HASHES], frame.script_hashes.as_str());
    assert!(frame.script_hashes.starts_with("'sha256-") && frame.script_hashes.ends_with('\''));
    let (status, headers, body) = get(&b, "assets/chart.js").await;
    assert_eq!((status, body), (StatusCode::OK, b.v.asset.clone()));
    assert_eq!(headers[header::CONTENT_TYPE], JAVASCRIPT);
    assert_eq!(headers[header::CACHE_CONTROL], IMMUTABLE);
    assert_eq!(headers[header::ACCEPT_RANGES], "none");
    assert!(headers.get(SCRIPT_HASHES).is_none());
}

impl Lookup {
    fn found(self) -> IsolatedFile {
        match self {
            Self::Found(file) => file,
            other => panic!("{other:?}"),
        }
    }
}

#[tokio::test]
async fn strong_quoted_etag() {
    let b = built().await;
    let (_, headers, body) = get(&b, FRAME).await;
    let frame_tag = format!("\"{}\"", sha256_hex(&body));
    assert_eq!(headers[header::ETAG], frame_tag.as_str());
    let (_, headers, _) = get(&b, "assets/chart.js").await;
    let asset_tag = format!("\"{}\"", b.v.asset_sha256);
    assert_eq!(headers[header::ETAG], asset_tag.as_str());
    let reads = b.store.reads.load(Ordering::SeqCst);
    for (file, tag) in [(FRAME, &frame_tag), ("assets/chart.js", &asset_tag)] {
        for sent in [tag.clone(), format!("W/{tag}, \"x\""), "*".to_owned()] {
            let mut h = HeaderMap::new();
            h.insert(header::IF_NONE_MATCH, HeaderValue::from_str(&sent).unwrap());
            let (status, headers, body) =
                send(&b.ui, b.tenant, "acme", &path("acme", &b.v.install.ui_sha256, file), h).await;
            assert_eq!(status, StatusCode::NOT_MODIFIED, "{file} {sent}");
            assert!(body.is_empty());
            assert_eq!(headers[header::ETAG], tag.as_str());
        }
    }
    assert_eq!(b.store.reads.load(Ordering::SeqCst), reads, "a 304 reads no blob");
}

#[tokio::test]
async fn a_miss_reads_nothing() {
    let b = built().await;
    let loads = b.store.loads.load(Ordering::SeqCst);
    for file in ["assets/missing.js", "frames/acc-example.nope.html", "ui-manifest.json"] {
        let (status, headers, body) = get(&b, file).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(headers[header::CACHE_CONTROL], "no-store");
        assert!(headers.get(header::ETAG).is_none());
        assert!(body.is_empty());
    }
    let (status, _, _) = send(
        &b.ui,
        b.tenant,
        "acme",
        "/acme/module-ui/Bad_Id/x/assets/chart.js",
        HeaderMap::new(),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    // Frames come from memory, so serving one reads nothing either.
    assert_eq!(get(&b, FRAME).await.0, StatusCode::OK);
    assert_eq!(b.store.reads.load(Ordering::SeqCst), 0);
    assert_eq!(b.store.loads.load(Ordering::SeqCst), loads, "only the startup load");
}

#[tokio::test]
async fn a_store_failure_is_503_no_store() {
    let b = built().await;
    b.store.fail.store(true, Ordering::SeqCst);
    let (status, headers, body) = get(&b, "assets/chart.js").await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(headers[header::CACHE_CONTROL], "no-store");
    assert_eq!(headers[header::RETRY_AFTER], "5");
    assert!(body.is_empty());
    // Before the startup load, every request is 503 too.
    let unloaded = IsolatedUi::new(b.store.clone(), b.ui.inner.files.clone(), b.ui.inner.origin.clone());
    let (status, headers, _) = send(
        &unloaded,
        b.tenant,
        "acme",
        &path("acme", &b.v.install.ui_sha256, FRAME),
        HeaderMap::new(),
    )
    .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(headers[header::CACHE_CONTROL], "no-store");
    assert_eq!(headers[header::RETRY_AFTER], "5");
}

#[tokio::test]
async fn off_without_origin_or_profile() {
    // The decision (C2): an origin of its own and the profile, else off.
    use core_settings::validators::isolated_origin;
    let headers = serde_json::json!({"isolated-ui": {"X-Content-Type-Options": "nosniff"}});
    let issuer = Some("https://auth.app.example");
    assert_eq!(isolated_origin("", "https://app.example", Some(&headers), issuer), None);
    assert_eq!(
        isolated_origin(
            ORIGIN,
            "https://app.example",
            Some(&serde_json::json!({"api": {}})),
            issuer
        ),
        None
    );
    assert_eq!(
        isolated_origin("https://app.example", "https://app.example", Some(&headers), issuer),
        None
    );
    assert_eq!(
        isolated_origin(ORIGIN, "https://app.example", Some(&headers), issuer).as_deref(),
        Some(ORIGIN)
    );
    // Off, the route serves nothing, even an indexed file, and reads nothing; on again, it serves.
    let b = built().await;
    b.on.store(false, Ordering::SeqCst);
    assert_eq!(b.ui.origin(), None);
    for file in [FRAME, "assets/chart.js"] {
        let (status, headers, _) = get(&b, file).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{file}");
        assert_eq!(headers[header::CACHE_CONTROL], "no-store");
    }
    assert_eq!(b.store.reads.load(Ordering::SeqCst), 0);
    // Off before the load is 404, not 503: nothing would be served.
    let unloaded = IsolatedUi::new(b.store.clone(), b.ui.inner.files.clone(), b.ui.inner.origin.clone());
    let (status, _, _) = send(
        &unloaded,
        b.tenant,
        "acme",
        &path("acme", &b.v.install.ui_sha256, FRAME),
        HeaderMap::new(),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    b.on.store(true, Ordering::SeqCst);
    assert_eq!(get(&b, FRAME).await.0, StatusCode::OK);
    // The origin handler tells the shells only on a change of the decision.
    assert!(!b.ui.apply_origin().await.unwrap(), "unchanged since the load");
    b.on.store(false, Ordering::SeqCst);
    assert!(b.ui.apply_origin().await.unwrap(), "turned off");
    assert!(!b.ui.apply_origin().await.unwrap(), "still off");
    b.on.store(true, Ordering::SeqCst);
    assert!(b.ui.apply_origin().await.unwrap(), "turned on");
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
    assert_eq!(FILES_METRIC, "kn.module.isolated_ui.files");
    assert_eq!(ENTRIES_METRIC, "kn.module.isolated_ui.index_entries");
    // The gauge records with no attribute at all.
    let source = include_str!("../isolated_ui.rs");
    assert!(source.contains("self.entries.record(count as u64, &[]);"));
}

#[test]
fn split_takes_the_raw_path() {
    assert_eq!(
        split("/acme/module-ui/acc-example/abc/frames/x.html"),
        Some(("acme", "acc-example", "abc", "frames/x.html"))
    );
    assert_eq!(
        split("/acme/module-ui/acc-example/abc/assets%2fx.js").map(|p| p.3),
        Some("assets%2fx.js")
    );
    assert_eq!(split("/acme/modules/acc-example/abc/x.js"), None);
    assert_eq!(split("/acme/module-ui/acc-example/abc"), None);
}
