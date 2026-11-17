//! A registered version's UI files on the app origin (kn-dev spec p4/08 C1 (a), C3–C6, C25, C26,
//! Annex B). **Security path**: this is the one route that puts module code on the app origin.
//!
//! `GET|HEAD /ui/modules/{moduleId}/{uiSha256}/{file}` (edge route `core.ui.modules`: root,
//! tenantless, public, profile `cacheable`) serves `ui-manifest.json` and the assets that manifest
//! pins, from the platform registry's blobs only. A tenant version's UI has no URL here: the
//! [`UiFiles`] index holds registry versions alone, withdrawn ones included.
//!
//! - **The index** (C6): `(moduleId, uiSha256)` to the version's file table (each listed path, its
//!   digest and its type) and its exposes. The startup task [`STARTUP`] loads it in one labelled
//!   platform read [`UI_READ`], bounded by `modules.registry.max-versions`; after that it changes
//!   only in the `ConfigChanged` handler of `module-versions` ([`UiFiles::follow`], rule 3). A
//!   request never reads the database to learn a file does not exist.
//! - **The bytes** come through [`ModuleBlobs`] into a process cache keyed by digest, bounded by
//!   `modules.ui.cache-bytes` (least recently used out first). Concurrent misses of one digest
//!   share one read. With the bound at `0`, a hit still reads one blob.
//! - **The answer** (Annex B): the type from a closed table, `Cache-Control: public,
//!   max-age=31536000, immutable`, `ETag: "<sha256>"` and `304` on a matching `If-None-Match`; a
//!   miss is `404` `no-store`; a store failure is `503` `no-store` with `Retry-After: 5`.
//!
//! [`UiFiles`] is also the UI manifest's [`ModuleBundles`] port (C7): the tenant's installs read in
//! the request's `TenantTx`, each registered version's UI from the index, so the manifest reads
//! no blob.

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse as _, Response};
use bytes::Bytes;
use core_api::ui_manifest::{BundleUi, ExposeKind, InstalledBundle, ModuleBundles};
use core_events::{ConfigDelivery, ConfigDispatcher, ConfigRegistry};
use futures::FutureExt as _;
use futures::future::{BoxFuture, Shared};
use kn_db::{Db, TenantTx};
use kn_service::{BoxError, Routes, StartupTask};
use opentelemetry::KeyValue;
use opentelemetry::metrics::Counter;
use serde_json::Value;
use uuid::Uuid;

use crate::fetch::Kind;
use crate::store::{Filter, ModuleBlobs, Version, platform};

/// The route (Annex B).
pub const PATH: &str = "/ui/modules/{module_id}/{ui_sha256}/{*file}";
/// The route's directory itself: `{*file}` matches no empty tail, so `…/{uiSha256}/` answers here
/// as a miss of the route, never through another route's refusal.
pub const DIRECTORY_PATH: &str = "/ui/modules/{module_id}/{ui_sha256}/";
/// The startup task that loads the index (C6); readiness waits for it.
pub const STARTUP: &str = "module ui index";
/// The label of the index's and the files' reads of the platform registry (C6).
pub const UI_READ: &str = "module-ui-read";
/// `modules.ui.cache-bytes` (C25).
pub const CACHE_BYTES: &str = "modules.ui.cache-bytes";
/// The seeded default of [`CACHE_BYTES`].
pub const CACHE_BYTES_DEFAULT: u64 = 67_108_864;
/// The UI manifest's file name under the route.
pub const UI_MANIFEST: &str = "ui-manifest.json";
/// `Cache-Control` of a served file: the path names its bytes (C4).
pub const IMMUTABLE: &str = "public, max-age=31536000, immutable";

/// The closed content-type table (C4): the type never comes from a fetched header.
pub fn content_type(path: &str) -> Option<&'static str> {
    if path == UI_MANIFEST {
        return Some("application/json");
    }
    let name = path.strip_prefix("assets/")?;
    let valid = !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'));
    (valid && name.ends_with(".js") && name != ".js").then_some("text/javascript; charset=utf-8")
}

pub(crate) fn module_id_ok(id: &str) -> bool {
    let bytes = id.as_bytes();
    (2..=63).contains(&bytes.len())
        && bytes[0].is_ascii_lowercase()
        && bytes[1..]
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-')
}

pub(crate) fn digest_ok(sha256: &str) -> bool {
    sha256.len() == 64 && sha256.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// One file the route serves: its digest and type.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileInfo {
    /// Lowercase hex SHA-256: the blob and the `ETag`.
    pub sha256: String,
    /// From [`content_type`].
    pub content_type: &'static str,
}

/// A registry version's UI as the index holds it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IndexedUi {
    /// The registry row.
    pub version_id: Uuid,
    /// The module.
    pub module_id: String,
    /// The module version.
    pub version: String,
    /// The UI manifest's digest.
    pub ui_sha256: String,
    /// Every servable path below `/ui/modules/{moduleId}/{uiSha256}/`.
    pub files: BTreeMap<String, FileInfo>,
    /// The exposes of a kind the shell loads (`block`, `action`).
    pub exposes: BTreeMap<String, ExposeKind>,
    /// Kn-dev spec p5/17 C22: a non-withdrawn distribution version that serves every tenant
    /// ([`crate::seed::version_serves_every_tenant`]): its bundle is in every tenant's UI manifest
    /// with no install.
    pub every_tenant: bool,
}

impl IndexedUi {
    /// The entry of the stored UI manifest `bytes` of `version` (its digest `ui_sha256`): the
    /// manifest itself, and each asset its `files` pins whose path the type table admits (the
    /// SRI digest names the blob). `None` when the bytes are not a UI manifest.
    pub fn parse(version_id: Uuid, module_id: &str, version: &str, ui_sha256: &str, bytes: &[u8]) -> Option<Self> {
        let document: Value = serde_json::from_slice(bytes).ok()?;
        let mut files = BTreeMap::new();
        files.insert(
            UI_MANIFEST.to_owned(),
            FileInfo {
                sha256: ui_sha256.to_owned(),
                content_type: "application/json",
            },
        );
        for (path, sri) in document.get("files").and_then(Value::as_object).into_iter().flatten() {
            let (Some(kind), Some(sha256)) = (content_type(path), sri.as_str().and_then(crate::ui::sri_hex)) else {
                continue;
            };
            if path == UI_MANIFEST {
                continue;
            }
            files.insert(
                path.clone(),
                FileInfo {
                    sha256,
                    content_type: kind,
                },
            );
        }
        let exposes = document
            .get("exposes")
            .and_then(Value::as_object)
            .into_iter()
            .flatten()
            .filter_map(|(key, expose)| {
                let kind = ExposeKind::parse(expose.get("kind")?.as_str()?)?;
                Some((key.clone(), kind))
            })
            .collect();
        Some(Self {
            version_id,
            module_id: module_id.to_owned(),
            version: version.to_owned(),
            ui_sha256: ui_sha256.to_owned(),
            files,
            exposes,
            every_tenant: false,
        })
    }
}

/// The index: every registry version with a `ui`.
#[derive(Clone, Debug, Default)]
pub struct Entries {
    by_pair: HashMap<(String, String), Arc<IndexedUi>>,
    by_version: HashMap<Uuid, Arc<IndexedUi>>,
}

impl Entries {
    /// The index of `versions`.
    pub fn new(versions: Vec<IndexedUi>) -> Self {
        let mut entries = Self::default();
        for version in versions {
            let version = Arc::new(version);
            entries
                .by_pair
                .insert((version.module_id.clone(), version.ui_sha256.clone()), version.clone());
            entries.by_version.insert(version.version_id, version);
        }
        entries
    }

    /// The entry of `(module_id, ui_sha256)`.
    pub fn pair(&self, module_id: &str, ui_sha256: &str) -> Option<&Arc<IndexedUi>> {
        self.by_pair.get(&(module_id.to_owned(), ui_sha256.to_owned()))
    }

    /// The versions whose bundle every tenant's UI manifest lists (kn-dev spec p5/17 C22), by
    /// module id.
    pub fn every_tenant(&self) -> Vec<&Arc<IndexedUi>> {
        let mut out: Vec<&Arc<IndexedUi>> = self.by_version.values().filter(|ui| ui.every_tenant).collect();
        out.sort_by(|a, b| a.module_id.cmp(&b.module_id).then(a.version_id.cmp(&b.version_id)));
        out
    }

    /// The entry of registry version `id`.
    pub fn version(&self, id: Uuid) -> Option<&Arc<IndexedUi>> {
        self.by_version.get(&id)
    }

    /// How many versions it holds.
    pub fn len(&self) -> usize {
        self.by_version.len()
    }

    /// Whether it holds none.
    pub fn is_empty(&self) -> bool {
        self.by_version.is_empty()
    }
}

/// A store read that failed.
#[derive(Clone, Debug, thiserror::Error)]
#[error("{0}")]
pub struct StoreError(pub String);

/// Where the index and the bytes come from: [`PgUiStore`] in a process, a stand-in in tests.
pub trait UiStore: Send + Sync + 'static {
    /// Every registry version with a `ui`, in one read.
    fn load(&self) -> BoxFuture<'_, Result<Vec<IndexedUi>, StoreError>>;
    /// The registry blob `sha256`.
    fn blob<'a>(&'a self, sha256: &'a str) -> BoxFuture<'a, Result<Option<Bytes>, StoreError>>;
}

/// [`UiStore`] on the platform registry, through labelled platform reads ([`UI_READ`]).
pub struct PgUiStore {
    db: Db,
    blobs: Arc<dyn ModuleBlobs>,
    max_versions: Arc<dyn Fn() -> u64 + Send + Sync>,
}

impl PgUiStore {
    /// The store of `db`'s registry; `max_versions` reads `modules.registry.max-versions`.
    pub fn new(db: Db, blobs: Arc<dyn ModuleBlobs>, max_versions: Arc<dyn Fn() -> u64 + Send + Sync>) -> Self {
        Self {
            db,
            blobs,
            max_versions,
        }
    }
}

/// The index's registry filter: every module, every tier, withdrawn versions too (C3: a withdrawn
/// version's installs keep their screens).
pub fn index_filter() -> Filter {
    Filter::default()
}

fn store_error(error: impl std::fmt::Display) -> StoreError {
    StoreError(error.to_string())
}

impl UiStore for PgUiStore {
    fn load(&self) -> BoxFuture<'_, Result<Vec<IndexedUi>, StoreError>> {
        Box::pin(async move {
            let mut tx = self.db.begin_platform_read(UI_READ).await.map_err(store_error)?;
            let filter = index_filter();
            // The manifest too: whether a version serves every tenant is read from it (C22).
            let versions: Vec<Version> = platform::list(&mut tx, &filter, true, (self.max_versions)())
                .await
                .map_err(store_error)?;
            let mut out = Vec::new();
            for version in versions {
                let Some(ui_sha256) = version.ui_sha256.as_deref() else {
                    continue;
                };
                let Some(manifest) = version.files.iter().find(|f| f.kind == Kind::UiManifest) else {
                    continue;
                };
                let bytes = platform::blob(&mut tx, self.blobs.as_ref(), &manifest.sha256)
                    .await
                    .map_err(store_error)?;
                let Some(bytes) = bytes else {
                    continue;
                };
                match IndexedUi::parse(version.id, &version.module_id, &version.version, ui_sha256, &bytes) {
                    Some(mut entry) => {
                        entry.every_tenant = crate::seed::version_serves_every_tenant(&version);
                        out.push(entry);
                    }
                    None => tracing::warn!(
                        module = %version.module_id,
                        version = %version.version,
                        "a registry version's stored UI manifest does not parse; its UI is not served"
                    ),
                }
            }
            tx.commit().await.map_err(store_error)?;
            Ok(out)
        })
    }

    fn blob<'a>(&'a self, sha256: &'a str) -> BoxFuture<'a, Result<Option<Bytes>, StoreError>> {
        Box::pin(async move {
            let mut tx = self.db.begin_platform_read(UI_READ).await.map_err(store_error)?;
            let bytes = platform::blob(&mut tx, self.blobs.as_ref(), sha256)
                .await
                .map_err(store_error)?;
            tx.commit().await.map_err(store_error)?;
            Ok(bytes)
        })
    }
}

/// The bytes cache (C6): by digest, least recently used out first, within the bound.
#[derive(Default)]
struct Cache {
    entries: HashMap<String, (Bytes, u64)>,
    order: BTreeMap<u64, String>,
    tick: u64,
    bytes: u64,
}

impl Cache {
    fn get(&mut self, sha256: &str) -> Option<Bytes> {
        self.tick += 1;
        let tick = self.tick;
        let (bytes, used) = self.entries.get_mut(sha256)?;
        self.order.remove(used);
        *used = tick;
        self.order.insert(tick, sha256.to_owned());
        Some(bytes.clone())
    }

    fn put(&mut self, sha256: &str, bytes: Bytes, bound: u64) {
        let size = bytes.len() as u64;
        if size > bound || self.entries.contains_key(sha256) {
            self.shrink(bound);
            return;
        }
        self.tick += 1;
        self.entries.insert(sha256.to_owned(), (bytes, self.tick));
        self.order.insert(self.tick, sha256.to_owned());
        self.bytes += size;
        self.shrink(bound);
    }

    fn shrink(&mut self, bound: u64) {
        while self.bytes > bound {
            let Some((_, oldest)) = self.order.pop_first() else {
                break;
            };
            if let Some((bytes, _)) = self.entries.remove(&oldest) {
                self.bytes -= bytes.len() as u64;
            }
        }
    }
}

type Flight = Shared<BoxFuture<'static, Result<Option<Bytes>, StoreError>>>;

struct Inner {
    store: Arc<dyn UiStore>,
    cache_bytes: Arc<dyn Fn() -> u64 + Send + Sync>,
    registry: OnceLock<ConfigRegistry<Entries>>,
    init: tokio::sync::Mutex<()>,
    cache: Mutex<Cache>,
    flights: Mutex<HashMap<String, Flight>>,
    cached_bytes: AtomicU64,
}

/// The UI file index, the bytes cache and the route's state (see the module docs).
#[derive(Clone)]
pub struct UiFiles {
    inner: Arc<Inner>,
}

impl std::fmt::Debug for UiFiles {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UiFiles").finish_non_exhaustive()
    }
}

/// What a request names, before any read.
#[derive(Debug, PartialEq, Eq)]
pub enum Lookup {
    /// The index has no such file.
    NotFound,
    /// The file and its digest.
    Found(FileInfo),
    /// The index is not loaded yet.
    NotLoaded,
}

impl UiFiles {
    /// Empty until [`UiFiles::load`]; `cache_bytes` reads `modules.ui.cache-bytes` on each put.
    pub fn new(store: Arc<dyn UiStore>, cache_bytes: Arc<dyn Fn() -> u64 + Send + Sync>) -> Self {
        Self {
            inner: Arc::new(Inner {
                store,
                cache_bytes,
                registry: OnceLock::new(),
                init: tokio::sync::Mutex::new(()),
                cache: Mutex::new(Cache::default()),
                flights: Mutex::new(HashMap::new()),
                cached_bytes: AtomicU64::new(0),
            }),
        }
    }

    /// The process's index over `db`'s registry, with the platform settings' bounds.
    pub fn of(db: Db, blobs: Arc<dyn ModuleBlobs>, settings: kn_settings::Settings) -> Self {
        let max = settings.clone();
        let store = PgUiStore::new(
            db,
            blobs,
            Arc::new(move || crate::settings::registry_max_versions(&max.platform())),
        );
        Self::new(
            Arc::new(store),
            Arc::new(move || settings.platform().u64_or(CACHE_BYTES, CACHE_BYTES_DEFAULT)),
        )
    }

    /// The startup load (C6). Subscribe the handler first: a change during the load is applied
    /// after it. A second call does nothing.
    pub async fn load(&self) -> Result<(), StoreError> {
        let _init = self.inner.init.lock().await;
        if self.inner.registry.get().is_some() {
            return Ok(());
        }
        let entries = Entries::new(self.inner.store.load().await?);
        metrics().versions(entries.len());
        let _ = self.inner.registry.set(ConfigRegistry::new(entries));
        Ok(())
    }

    /// Whether the startup load has succeeded.
    pub fn is_loaded(&self) -> bool {
        self.inner.registry.get().is_some()
    }

    /// The index; `None` before the load.
    pub fn entries(&self) -> Option<Arc<Entries>> {
        self.inner.registry.get().map(ConfigRegistry::get)
    }

    /// The handler (rule 3): a platform `module-versions` delivery, or any `reloaded`, reads the
    /// index again. A tenant's own versions never reach it. A failed read keeps the index.
    pub async fn apply(&self, delivery: &ConfigDelivery) -> Result<(), BoxError> {
        if delivery.tenant().is_some() && !delivery.is_reloaded() {
            return Ok(());
        }
        let _init = self.inner.init.lock().await;
        let Some(registry) = self.inner.registry.get() else {
            return Ok(());
        };
        registry
            .apply(delivery, |_, _| async {
                let entries = Entries::new(self.inner.store.load().await?);
                metrics().versions(entries.len());
                Ok::<_, StoreError>(entries)
            })
            .await?;
        Ok(())
    }

    /// Adds the handler to `dispatcher` on `module-versions` (spec p4/01 C20).
    pub fn follow(&self, dispatcher: ConfigDispatcher) -> ConfigDispatcher {
        let files = self.clone();
        dispatcher.on(crate::api::CONFIG_COLLECTION, move |delivery| {
            let files = files.clone();
            async move { files.apply(&delivery).await }
        })
    }

    /// The startup task [`STARTUP`].
    pub fn startup(&self) -> StartupTask {
        let files = self.clone();
        StartupTask::new(STARTUP, move || {
            let files = files.clone();
            async move { files.load().await.map_err(BoxError::from) }
        })
    }

    /// What `(module_id, ui_sha256, file)` names, from memory alone.
    pub fn lookup(&self, module_id: &str, ui_sha256: &str, file: &str) -> Lookup {
        let Some(entries) = self.entries() else {
            return Lookup::NotLoaded;
        };
        if !module_id_ok(module_id) || !digest_ok(ui_sha256) {
            return Lookup::NotFound;
        }
        match entries.pair(module_id, ui_sha256).and_then(|ui| ui.files.get(file)) {
            Some(info) => Lookup::Found(info.clone()),
            None => Lookup::NotFound,
        }
    }

    /// The bytes of blob `sha256`: from the cache, else one read shared by every concurrent miss.
    pub async fn bytes(&self, sha256: &str) -> Result<Option<Bytes>, StoreError> {
        let store = self.inner.store.clone();
        let digest = sha256.to_owned();
        self.bytes_with(sha256, sha256, async move { store.blob(&digest).await }.boxed())
            .await
    }

    /// The bytes of blob `sha256` from the shared cache, else `read`, shared by every concurrent
    /// miss of the same `flight` (kn-dev spec p4/14 C4: a tenant's isolated files come through
    /// this cache too, each tenant's reads in a flight of its own). The caller checked its index
    /// first, so the cache answers only digests the caller may serve.
    pub async fn bytes_with(
        &self,
        flight: &str,
        sha256: &str,
        read: BoxFuture<'static, Result<Option<Bytes>, StoreError>>,
    ) -> Result<Option<Bytes>, StoreError> {
        if let Some(bytes) = self.cache().get(sha256) {
            return Ok(Some(bytes));
        }
        let shared = {
            let mut flights = self.inner.flights.lock().unwrap_or_else(PoisonError::into_inner);
            flights
                .entry(flight.to_owned())
                .or_insert_with(|| read.shared())
                .clone()
        };
        let read = shared.await;
        self.inner
            .flights
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(flight);
        if let Ok(Some(bytes)) = &read {
            let bound = (self.inner.cache_bytes)();
            let mut cache = self.cache();
            cache.put(sha256, bytes.clone(), bound);
            self.inner.cached_bytes.store(cache.bytes, AtomicOrdering::Relaxed);
            metrics().cached(cache.bytes);
        }
        read
    }

    fn cache(&self) -> std::sync::MutexGuard<'_, Cache> {
        self.inner.cache.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The bytes the cache holds now.
    pub fn cached_bytes(&self) -> u64 {
        self.inner.cached_bytes.load(AtomicOrdering::Relaxed)
    }

    /// The answer to one request (Annex B).
    pub async fn answer(&self, module_id: &str, ui_sha256: &str, file: &str, headers: &HeaderMap) -> Response {
        let info = match self.lookup(module_id, ui_sha256, file) {
            Lookup::Found(info) => info,
            Lookup::NotFound => {
                metrics().file(Outcome::NotFound);
                return no_store(StatusCode::NOT_FOUND, false);
            }
            Lookup::NotLoaded => {
                metrics().file(Outcome::Unavailable);
                return no_store(StatusCode::SERVICE_UNAVAILABLE, true);
            }
        };
        let etag = format!("\"{}\"", info.sha256);
        if not_modified(headers, &etag) {
            metrics().file(Outcome::NotModified);
            let mut response = StatusCode::NOT_MODIFIED.into_response();
            file_headers(response.headers_mut(), &info, &etag, None);
            return response;
        }
        match self.bytes(&info.sha256).await {
            Ok(Some(bytes)) => {
                metrics().file(Outcome::Served);
                let length = bytes.len();
                let mut response = (StatusCode::OK, bytes).into_response();
                file_headers(response.headers_mut(), &info, &etag, Some(length));
                response
            }
            Ok(None) => {
                // The version left the registry before this process's index heard of it.
                metrics().file(Outcome::NotFound);
                no_store(StatusCode::NOT_FOUND, false)
            }
            Err(error) => {
                tracing::warn!(error = %error, "a module UI file could not be read");
                metrics().file(Outcome::Unavailable);
                no_store(StatusCode::SERVICE_UNAVAILABLE, true)
            }
        }
    }
}

fn file_headers(headers: &mut HeaderMap, info: &FileInfo, etag: &str, length: Option<usize>) {
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(info.content_type));
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static(IMMUTABLE));
    if let Ok(etag) = HeaderValue::from_str(etag) {
        headers.insert(header::ETAG, etag);
    }
    headers.insert(header::ACCEPT_RANGES, HeaderValue::from_static("none"));
    if let Some(length) = length {
        headers.insert(header::CONTENT_LENGTH, HeaderValue::from(length));
    }
}

fn no_store(status: StatusCode, retry: bool) -> Response {
    let mut response = status.into_response();
    let headers = response.headers_mut();
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    if retry {
        headers.insert(header::RETRY_AFTER, HeaderValue::from_static("5"));
    }
    response
}

/// Whether `If-None-Match` matches `etag` (RFC 9110 §13.1.2: a weak comparison, `*` matches).
pub(crate) fn not_modified(headers: &HeaderMap, etag: &str) -> bool {
    headers
        .get_all(header::IF_NONE_MATCH)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .map(str::trim)
        .any(|tag| tag == "*" || tag.trim_start_matches("W/") == etag)
}

/// `GET /ui/modules/{moduleId}/{uiSha256}/{file}`; `HEAD` answers the same headers.
async fn file(
    State(files): State<UiFiles>,
    Path(parts): Path<(String, String, String)>,
    headers: HeaderMap,
) -> Response {
    let (module_id, ui_sha256, file) = parts;
    files.answer(&module_id, &ui_sha256, &file, &headers).await
}

/// `GET /ui/modules/{moduleId}/{uiSha256}/`: no file is named, so the route's miss (`404`
/// `no-store`, no body), or its `503` before the index is loaded.
async fn directory(State(files): State<UiFiles>, Path(parts): Path<(String, String)>, headers: HeaderMap) -> Response {
    let (module_id, ui_sha256) = parts;
    files.answer(&module_id, &ui_sha256, "", &headers).await
}

/// Adds the route and its directory.
pub fn add<S>(routes: Routes<S>) -> Routes<S>
where
    S: Clone + Send + Sync + 'static,
    UiFiles: axum::extract::FromRef<S>,
{
    routes.get(PATH, file).get(DIRECTORY_PATH, directory)
}

// ---- The manifest's port (C7) ----

const INSTALLS: &str = "SELECT id, module_id, version, status, module_version_id FROM tenant_module \
     WHERE tenant_id = $1 ORDER BY module_id, id";

impl ModuleBundles for UiFiles {
    fn installed<'a>(&'a self, tx: &'a mut TenantTx<'_>) -> BoxFuture<'a, Result<Vec<InstalledBundle>, String>> {
        Box::pin(async move {
            let tenant = tx.tenant().as_uuid();
            let rows: Vec<(Uuid, String, String, String, Option<Uuid>)> = sqlx::query_as(INSTALLS)
                .bind(tenant)
                .fetch_all(tx.conn())
                .await
                .map_err(|e| e.to_string())?;
            let entries = self.entries().unwrap_or_default();
            // Kn-dev spec p5/17 C22: a distribution platform version's bundle, in every tenant,
            // with no install (its id is the registry version's). A tenant cannot install one
            // (spec p4/03 C2), so no install row shares its module id.
            let platform: Vec<InstalledBundle> = entries
                .every_tenant()
                .into_iter()
                .filter(|ui| !rows.iter().any(|row| row.1 == ui.module_id))
                .map(|ui| InstalledBundle {
                    install_id: ui.version_id,
                    module_id: ui.module_id.clone(),
                    version: ui.version.clone(),
                    status: "active".to_owned(),
                    registered: true,
                    ui: Some(BundleUi {
                        ui_sha256: ui.ui_sha256.clone(),
                        exposes: ui.exposes.clone(),
                    }),
                })
                .collect();
            Ok(rows
                .into_iter()
                .map(|(install_id, module_id, version, status, registry_version)| {
                    let ui = registry_version.and_then(|id| entries.version(id)).map(|ui| BundleUi {
                        ui_sha256: ui.ui_sha256.clone(),
                        exposes: ui.exposes.clone(),
                    });
                    InstalledBundle {
                        install_id,
                        module_id,
                        version,
                        status,
                        registered: registry_version.is_some(),
                        ui,
                    }
                })
                .chain(platform)
                .collect())
        })
    }
}

// ---- Metrics (C26): no tenant or module label ----

/// A file request's outcome.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// `200`.
    Served,
    /// `304`.
    NotModified,
    /// `404`.
    NotFound,
    /// `503`.
    Unavailable,
}

impl Outcome {
    /// The label value.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Served => "served",
            Self::NotModified => "not_modified",
            Self::NotFound => "not_found",
            Self::Unavailable => "unavailable",
        }
    }
}

/// The labels of `kn_module_ui_files_total`: `outcome` alone, so no request grows a series.
pub fn file_labels(outcome: Outcome) -> [KeyValue; 1] {
    [KeyValue::new("outcome", outcome.as_str())]
}

struct Metrics {
    files: Counter<u64>,
    cache: opentelemetry::metrics::Gauge<u64>,
    versions: opentelemetry::metrics::Gauge<u64>,
}

impl Metrics {
    fn file(&self, outcome: Outcome) {
        self.files.add(1, &file_labels(outcome));
    }

    fn cached(&self, bytes: u64) {
        self.cache.record(bytes, &[]);
    }

    fn versions(&self, count: usize) {
        self.versions.record(count as u64, &[]);
    }
}

fn metrics() -> &'static Metrics {
    static METRICS: OnceLock<Metrics> = OnceLock::new();
    METRICS.get_or_init(|| {
        let meter = opentelemetry::global::meter("kn-core");
        Metrics {
            files: meter
                .u64_counter("kn.module.ui.files")
                .with_description("Module UI file requests by outcome (spec p4/08 C26).")
                .build(),
            cache: meter
                .u64_gauge("kn.module.ui.cache_bytes")
                .with_unit("By")
                .with_description("Bytes of module UI files this process caches (spec p4/08 C26).")
                .build(),
            versions: meter
                .u64_gauge("kn.module.ui.index_versions")
                .with_description("Registry versions with a UI in this process's index (spec p4/08 C26).")
                .build(),
        }
    })
}

#[cfg(test)]
mod tests;
