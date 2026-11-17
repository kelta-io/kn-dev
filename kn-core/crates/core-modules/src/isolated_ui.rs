//! A tenant version's UI files on the isolated origin (kn-dev spec p4/14 C2–C7, C9, C20, Annex
//! A). **Security path**: this route serves code nobody vouched for, so it answers only on the
//! isolated host (edge route `core.ui.isolated`, base `isolated-ui`), only per tenant, and only for
//! installs that may run.
//!
//! `GET|HEAD /{slug}/module-ui/{moduleId}/{uiSha256}/{file}` serves, for an install of the tenant
//! that is `active` or `pending`, of a tenant version with that module id and UI digest:
//!
//! - `frames/<key>.html` for each `block` expose: the frame document core writes ([`frame`],
//!   Annex A), `text/html`, `no-cache`, and `Kn-Script-Hashes` for the edge's `{scriptHashes}`;
//! - each asset the stored UI manifest pins (`assets/…`, ending `.js`), `text/javascript`,
//!   `immutable`.
//!
//! Every answer carries `Access-Control-Allow-Origin: *` (an opaque frame's module-script fetches
//! are CORS requests from origin `null`; the files hold no data), a strong `ETag` and `304` on a
//! match; a miss is `404` `no-store` from memory, a store failure `503` `no-store` with
//! `Retry-After: 5`. The tenant comes from the edge's assertion (`tid`) and the path's slug must be
//! its slug. While isolated UI is off (C2) every request is `404`.
//!
//! - **The index** (C7, rule 3): per tenant, `(moduleId, uiSha256)` to the version's files and
//!   frame documents. The startup task [`STARTUP`] loads it, one `TenantTx` per tenant; after that
//!   a tenant's entry changes only in the `ConfigChanged` handler of `tenant-modules` (that tenant
//!   reloaded) and of `tenants` (a gone or unroutable tenant's entry goes, a renamed slug reloads).
//!   A version whose manifest holds a value off Annex A's grammars is not indexed.
//! - **The bytes** come through [`ModuleBlobs`] in the tenant's `TenantTx`, into spec p4/08's bytes
//!   cache ([`UiFiles::bytes_with`]); the index check comes first.
//! - **The manifest** (C9): [`IsolatedUi`] is the [`IsolatedModules`] port: install facts read in
//!   the request's `TenantTx`, each version's digest and blocks from the index.
//! - **Off or origin changed** (C9): the `ConfigChanged` handler of `setting-platform-values`
//!   decides "off" again; when that or the origin changed it loops the tenants and enqueues, in
//!   each tenant's `TenantTx`, a `kn.config.reload` of [`RELOAD`] through the outbox, which the
//!   realtime hub turns into that tenant's `manifest.changed` (rule 3, rule 8).

pub mod frame;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError, Weak};

use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse as _, Response};
use bytes::Bytes;
use core_api::ui_manifest::{IsolatedInstall, IsolatedModules};
use core_events::{ConfigDelivery, ConfigDispatcher, ConfigRegistry};
use core_settings::api::RequestHead;
use futures::FutureExt as _;
use futures::future::BoxFuture;
use kn_db::{Db, TenantId, TenantTx};
use kn_service::{BoxError, Routes, StartupTask};
use opentelemetry::KeyValue;
use opentelemetry::metrics::Counter;
use serde_json::Value;
use uuid::Uuid;

use crate::store::ModuleBlobs;
use crate::ui_files::{IMMUTABLE, StoreError, UiFiles, not_modified};

/// The route (Annex A).
pub const PATH: &str = "/{slug}/module-ui/{module_id}/{ui_sha256}/{*file}";
/// The route's first segment under the slug: a reserved first segment of a `ui-routes` path.
pub const SEGMENT: &str = "module-ui";
/// The startup task that loads the index (C7); readiness waits for it.
pub const STARTUP: &str = "module isolated ui index";
/// The collection of the per-tenant `kn.config.reload` that tells a tenant's shells to re-read
/// their manifest after an isolated-origin change (C9). Nothing is stored under it.
pub const RELOAD: &str = "ui-isolated-modules";
/// The header core names the frame's inline script hash in (kn-edge → Response headers).
pub const SCRIPT_HASHES: &str = "kn-script-hashes";
/// `Content-Type` of a frame document.
pub const HTML: &str = "text/html; charset=utf-8";
/// `Content-Type` of an asset.
pub const JAVASCRIPT: &str = "text/javascript; charset=utf-8";
/// The collection whose `ConfigChanged` reloads a tenant (spec p4/03 C19).
pub const TENANT_MODULES: &str = crate::installs::TYPE;
/// The tenant lifecycle's collection.
pub const TENANTS: &str = "tenants";

/// One file of an isolated version: an asset's blob, or a frame document.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum IsolatedFile {
    /// A pinned asset: its blob digest.
    Asset {
        /// Lowercase hex SHA-256: the blob and the `ETag`.
        sha256: String,
    },
    /// A frame document core wrote.
    Frame(Arc<frame::Frame>),
}

/// One install's isolated UI, as the index holds it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IsolatedVersion {
    /// The install's id.
    pub install_id: Uuid,
    /// The tenant version's row.
    pub version_id: Uuid,
    /// The module.
    pub module_id: String,
    /// The UI manifest's digest.
    pub ui_sha256: String,
    /// Every servable path below `/{slug}/module-ui/{moduleId}/{uiSha256}/`.
    pub files: BTreeMap<String, IsolatedFile>,
    /// The `block` keys.
    pub blocks: BTreeSet<String>,
}

/// One install row the store read: an install that may run, of a tenant version with a `ui`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredInstall {
    /// The install's id.
    pub install_id: Uuid,
    /// The tenant version's row.
    pub version_id: Uuid,
    /// The module.
    pub module_id: String,
    /// The UI manifest's digest.
    pub ui_sha256: String,
    /// The stored UI manifest's bytes.
    pub manifest: Bytes,
}

impl IsolatedVersion {
    /// The entry of `install` in tenant `slug`; `None` when its manifest does not parse or holds a
    /// value off Annex A's grammars (C7: such a version is not indexed).
    pub fn parse(slug: &str, install: &StoredInstall) -> Option<Self> {
        let document: Value = serde_json::from_slice(&install.manifest).ok()?;
        let mut files = BTreeMap::new();
        for (path, sri) in document.get("files").and_then(Value::as_object).into_iter().flatten() {
            let sri = sri.as_str().unwrap_or_default();
            if !frame::asset_ok(path) || !frame::sri_ok(sri) {
                return None;
            }
            files.insert(
                path.clone(),
                IsolatedFile::Asset {
                    sha256: crate::ui::sri_hex(sri)?,
                },
            );
        }
        let mut blocks = BTreeSet::new();
        for (key, expose) in document.get("exposes").and_then(Value::as_object).into_iter().flatten() {
            if expose.get("kind").and_then(Value::as_str) != Some("block") {
                continue;
            }
            let written = frame::document(slug, &install.module_id, &install.ui_sha256, key, &document).ok()?;
            files.insert(frame::file_name(key), IsolatedFile::Frame(Arc::new(written)));
            blocks.insert(key.clone());
        }
        Some(Self {
            install_id: install.install_id,
            version_id: install.version_id,
            module_id: install.module_id.clone(),
            ui_sha256: install.ui_sha256.clone(),
            files,
            blocks,
        })
    }
}

/// One tenant's entry.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TenantIndex {
    /// The slug its frame documents were written for.
    pub slug: String,
    by_pair: HashMap<(String, String), Arc<IsolatedVersion>>,
    by_install: HashMap<Uuid, Arc<IsolatedVersion>>,
}

impl TenantIndex {
    /// The entry of `installs` in tenant `slug`; a version that does not parse is left out and
    /// logged.
    pub fn new(slug: &str, installs: &[StoredInstall]) -> Self {
        let mut index = Self {
            slug: slug.to_owned(),
            ..Self::default()
        };
        for install in installs {
            let Some(version) = IsolatedVersion::parse(slug, install) else {
                tracing::warn!(
                    module = %install.module_id,
                    "an isolated version's stored UI manifest is off its grammar; its UI is not served"
                );
                continue;
            };
            let version = Arc::new(version);
            index
                .by_pair
                .insert((version.module_id.clone(), version.ui_sha256.clone()), version.clone());
            index.by_install.insert(version.install_id, version);
        }
        index
    }

    /// The version of `(module_id, ui_sha256)`.
    pub fn pair(&self, module_id: &str, ui_sha256: &str) -> Option<&Arc<IsolatedVersion>> {
        self.by_pair.get(&(module_id.to_owned(), ui_sha256.to_owned()))
    }

    /// The version install `id` runs.
    pub fn install(&self, id: Uuid) -> Option<&Arc<IsolatedVersion>> {
        self.by_install.get(&id)
    }

    /// How many versions it holds.
    pub fn len(&self) -> usize {
        self.by_install.len()
    }

    /// Whether it holds none.
    pub fn is_empty(&self) -> bool {
        self.by_install.is_empty()
    }

    /// Whether `other` gives a manifest the same isolated members: the same slug, installs,
    /// versions and UI digests.
    pub fn serves_as(&self, other: &Self) -> bool {
        self.slug == other.slug
            && self.by_install.len() == other.by_install.len()
            && self.by_install.iter().all(|(id, version)| {
                other
                    .by_install
                    .get(id)
                    .is_some_and(|o| o.version_id == version.version_id && o.ui_sha256 == version.ui_sha256)
            })
    }
}

/// Every tenant's entry.
pub type Index = HashMap<TenantId, Arc<TenantIndex>>;

/// A tenant's slug and its runnable installs, as [`IsolatedStore::load`] reads them.
pub type Loaded = (String, Vec<StoredInstall>);

/// Where the index and the bytes come from: [`PgIsolatedStore`] in a process, a stand-in in
/// tests.
pub trait IsolatedStore: Send + Sync + 'static {
    /// Whether the tenants are known yet (the startup load waits for them).
    fn ready(&self) -> bool;
    /// The routable tenants now: id and slug.
    fn tenants(&self) -> Vec<(TenantId, String)>;
    /// The installs of `tenant` that may run, of a tenant version with a `ui`, read in one
    /// `TenantTx`; `None` when the tenant is gone or not routable.
    fn load(&self, tenant: TenantId) -> BoxFuture<'_, Result<Option<Loaded>, StoreError>>;
    /// The blob `sha256` of `tenant`'s store.
    fn blob(&self, tenant: TenantId, sha256: String) -> BoxFuture<'static, Result<Option<Bytes>, StoreError>>;
}

const INSTALLS: &str = "SELECT m.id, v.id, m.module_id, v.ui_sha256, f.sha256 FROM tenant_module m \
     JOIN tenant_module_version v ON v.tenant_id = m.tenant_id AND v.id = m.tenant_module_version_id \
     JOIN tenant_module_version_file f ON f.tenant_id = v.tenant_id AND f.version_id = v.id \
     AND f.kind = 'ui-manifest' \
     WHERE m.tenant_id = $1 AND m.status IN ('active', 'pending') AND v.ui_sha256 IS NOT NULL \
     ORDER BY m.module_id, m.id";

const MANIFEST_INSTALLS: &str = "SELECT id, module_id, version, name, status, tenant_module_version_id \
     FROM tenant_module WHERE tenant_id = $1 AND tenant_module_version_id IS NOT NULL ORDER BY module_id, id";

fn store_error(error: impl std::fmt::Display) -> StoreError {
    StoreError(error.to_string())
}

/// [`IsolatedStore`] on the tenants' own module stores, one `TenantTx` per tenant (rule 4).
pub struct PgIsolatedStore {
    db: Db,
    blobs: Arc<dyn ModuleBlobs>,
    tenants: core_tenancy::registry::TenantRegistry,
}

impl PgIsolatedStore {
    /// The store of `db`'s tenants.
    pub fn new(db: Db, blobs: Arc<dyn ModuleBlobs>, tenants: core_tenancy::registry::TenantRegistry) -> Self {
        Self { db, blobs, tenants }
    }
}

impl IsolatedStore for PgIsolatedStore {
    fn ready(&self) -> bool {
        self.tenants.is_loaded()
    }

    fn tenants(&self) -> Vec<(TenantId, String)> {
        self.tenants
            .snapshot()
            .routable()
            .map(|t| (t.id, t.slug.clone()))
            .collect()
    }

    fn load(&self, tenant: TenantId) -> BoxFuture<'_, Result<Option<Loaded>, StoreError>> {
        Box::pin(async move {
            let Some(row) = self.tenants.get(tenant).filter(|t| t.is_routable()) else {
                return Ok(None);
            };
            let mut tx = self.db.begin_tenant(&row.scope()).await.map_err(store_error)?;
            let rows: Vec<(Uuid, Uuid, String, String, String)> = sqlx::query_as(INSTALLS)
                .bind(tenant.as_uuid())
                .fetch_all(tx.conn())
                .await
                .map_err(store_error)?;
            let mut out = Vec::with_capacity(rows.len());
            for (install_id, version_id, module_id, ui_sha256, manifest_sha) in rows {
                let bytes = crate::store::tenant::blob(&mut tx, self.blobs.as_ref(), &manifest_sha)
                    .await
                    .map_err(store_error)?;
                let Some(manifest) = bytes else { continue };
                out.push(StoredInstall {
                    install_id,
                    version_id,
                    module_id,
                    ui_sha256,
                    manifest,
                });
            }
            tx.commit().await.map_err(store_error)?;
            Ok(Some((row.slug.clone(), out)))
        })
    }

    fn blob(&self, tenant: TenantId, sha256: String) -> BoxFuture<'static, Result<Option<Bytes>, StoreError>> {
        let db = self.db.clone();
        let blobs = self.blobs.clone();
        let scope = self.tenants.get(tenant).map(|t| t.scope());
        Box::pin(async move {
            let Some(scope) = scope else { return Ok(None) };
            let mut tx = db.begin_tenant(&scope).await.map_err(store_error)?;
            let bytes = crate::store::tenant::blob(&mut tx, blobs.as_ref(), &sha256)
                .await
                .map_err(store_error)?;
            tx.commit().await.map_err(store_error)?;
            Ok(bytes)
        })
    }
}

/// The origin decision (C2): the isolated origin while isolated UI is on.
pub type OriginSource = Arc<dyn Fn() -> Option<String> + Send + Sync>;

/// What the origin handler needs to tell every tenant's shells (C9).
#[derive(Clone)]
pub struct Notifier {
    db: Db,
    tenants: core_tenancy::registry::TenantRegistry,
    outbox: kn_outbox::Outbox,
}

impl Notifier {
    /// Enqueues through `outbox`, one `TenantTx` of `db` per tenant of `tenants`.
    pub fn new(db: Db, tenants: core_tenancy::registry::TenantRegistry, outbox: kn_outbox::Outbox) -> Self {
        Self { db, tenants, outbox }
    }

    /// One `kn.config.reload` of [`RELOAD`] per routable tenant, each in its own `TenantTx`.
    pub async fn notify(&self) -> Result<usize, BoxError> {
        let context = kn_nats::EventContext::default();
        let mut sent = 0;
        for tenant in self.tenants.snapshot().routable() {
            let mut tx = self.db.begin_tenant(&tenant.scope()).await?;
            let pending = kn_nats::config::enqueue_reload(&self.outbox, &mut tx, RELOAD, &context).await?;
            self.outbox.commit(tx, vec![pending]).await?;
            sent += 1;
        }
        Ok(sent)
    }

    /// One `kn.config.reload` of [`RELOAD`] for `tenant`, when it is routable.
    pub async fn notify_tenant(&self, tenant: TenantId) -> Result<bool, BoxError> {
        let snapshot = self.tenants.snapshot();
        let Some(tenant) = snapshot.routable().find(|t| t.id == tenant) else {
            return Ok(false);
        };
        let context = kn_nats::EventContext::default();
        let mut tx = self.db.begin_tenant(&tenant.scope()).await?;
        let pending = kn_nats::config::enqueue_reload(&self.outbox, &mut tx, RELOAD, &context).await?;
        self.outbox.commit(tx, vec![pending]).await?;
        Ok(true)
    }
}

/// A delivery the worker applies (see [`IsolatedUi::follow`]).
enum Job {
    Modules(ConfigDelivery),
    Tenants(ConfigDelivery),
    Origin,
}

struct Inner {
    store: Arc<dyn IsolatedStore>,
    files: UiFiles,
    origin: OriginSource,
    registry: OnceLock<ConfigRegistry<Index>>,
    init: tokio::sync::Mutex<()>,
    last_origin: Mutex<Option<Option<String>>>,
    notifier: Option<Notifier>,
    auth: Option<core_authz::Authenticator>,
    jobs: OnceLock<tokio::sync::mpsc::UnboundedSender<Job>>,
    /// The `tenant-modules` change deliveries the worker finished, see [`IsolatedUi::changes_applied`].
    changes_applied: AtomicU64,
}

/// The isolated index, the route's state and the manifest's port (see the module docs).
#[derive(Clone)]
pub struct IsolatedUi {
    inner: Arc<Inner>,
}

impl std::fmt::Debug for IsolatedUi {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("IsolatedUi").finish_non_exhaustive()
    }
}

/// What a request names, before any read.
#[derive(Debug, PartialEq, Eq)]
pub enum Lookup {
    /// Not served: isolated UI off, another tenant's, unlisted, not installed.
    NotFound,
    /// The file.
    Found(IsolatedFile),
    /// The index is not loaded yet.
    NotLoaded,
}

impl IsolatedUi {
    /// Empty until [`IsolatedUi::load`]. `files` holds the bytes cache it shares; `origin` decides
    /// "off" (C2).
    pub fn new(store: Arc<dyn IsolatedStore>, files: UiFiles, origin: OriginSource) -> Self {
        Self::with_parts(store, files, origin, None, None)
    }

    fn with_parts(
        store: Arc<dyn IsolatedStore>,
        files: UiFiles,
        origin: OriginSource,
        notifier: Option<Notifier>,
        auth: Option<core_authz::Authenticator>,
    ) -> Self {
        Self {
            inner: Arc::new(Inner {
                store,
                files,
                origin,
                registry: OnceLock::new(),
                init: tokio::sync::Mutex::new(()),
                last_origin: Mutex::new(None),
                notifier,
                auth,
                jobs: OnceLock::new(),
                changes_applied: AtomicU64::new(0),
            }),
        }
    }

    /// The process's index: the tenants' stores of `db`, the origin from the platform settings and
    /// the issuer base, the shells told through `outbox`, the route's callers checked by `auth`.
    #[allow(clippy::too_many_arguments)]
    pub fn of(
        db: Db,
        blobs: Arc<dyn ModuleBlobs>,
        tenants: core_tenancy::registry::TenantRegistry,
        files: UiFiles,
        settings: kn_settings::Settings,
        issuer: Option<String>,
        outbox: kn_outbox::Outbox,
        auth: core_authz::Authenticator,
    ) -> Self {
        let origin: OriginSource =
            Arc::new(move || core_settings::validators::isolated_origin_of(&settings.platform(), issuer.as_deref()));
        let store = PgIsolatedStore::new(db.clone(), blobs, tenants.clone());
        Self::with_parts(
            Arc::new(store),
            files,
            origin,
            Some(Notifier::new(db, tenants, outbox)),
            Some(auth),
        )
    }

    /// The isolated origin now (C2); `None` while isolated UI is off.
    pub fn origin(&self) -> Option<String> {
        (self.inner.origin)()
    }

    async fn read_all(&self) -> Result<Index, StoreError> {
        let mut index = Index::new();
        for (tenant, _) in self.inner.store.tenants() {
            if let Some((slug, installs)) = self.inner.store.load(tenant).await? {
                index.insert(tenant, Arc::new(TenantIndex::new(&slug, &installs)));
            }
        }
        Ok(index)
    }

    fn entries_count(index: &Index) -> usize {
        index.values().map(|t| t.len()).sum()
    }

    /// The startup load (C7): every routable tenant, one `TenantTx` each. Subscribe the handlers
    /// first: a change during the load is applied after it. A second call does nothing.
    pub async fn load(&self) -> Result<(), StoreError> {
        let _init = self.inner.init.lock().await;
        if self.inner.registry.get().is_some() {
            return Ok(());
        }
        if !self.inner.store.ready() {
            return Err(StoreError("the tenants are not loaded yet".into()));
        }
        let index = self.read_all().await?;
        metrics().entries(Self::entries_count(&index));
        *self.last_origin() = Some(self.origin());
        let _ = self.inner.registry.set(ConfigRegistry::new(index));
        Ok(())
    }

    fn last_origin(&self) -> std::sync::MutexGuard<'_, Option<Option<String>>> {
        self.inner.last_origin.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether the startup load has succeeded.
    pub fn is_loaded(&self) -> bool {
        self.inner.registry.get().is_some()
    }

    /// The index; `None` before the load.
    pub fn index(&self) -> Option<Arc<Index>> {
        self.inner.registry.get().map(ConfigRegistry::get)
    }

    /// The `tenant-modules` handler (rule 3): a tenant's change reloads that tenant in one
    /// `TenantTx`; a reload of every tenant, or `reloaded`, reloads them all. A failed read keeps
    /// the index.
    pub async fn apply(&self, delivery: &ConfigDelivery) -> Result<(), BoxError> {
        let named = match delivery.requested_reload() {
            Some(reload) => reload.tenant(),
            None if delivery.is_reloaded() => None,
            None => match delivery.tenant() {
                Some(tenant) => Some(tenant),
                // A platform change of `tenant-modules` names no tenant's install.
                None => return Ok(()),
            },
        };
        let _init = self.inner.init.lock().await;
        let Some(registry) = self.inner.registry.get() else {
            return Ok(());
        };
        registry
            .apply(delivery, |current, _| async move {
                let next = match named {
                    Some(tenant) => {
                        let mut next = (*current).clone();
                        match self.inner.store.load(tenant).await? {
                            Some((slug, installs)) => {
                                next.insert(tenant, Arc::new(TenantIndex::new(&slug, &installs)));
                            }
                            None => {
                                next.remove(&tenant);
                            }
                        }
                        next
                    }
                    None => self.read_all().await?,
                };
                metrics().entries(Self::entries_count(&next));
                Ok::<_, StoreError>(next)
            })
            .await?;
        Ok(())
    }

    /// The `tenants` handler (rule 3): a tenant gone or no longer routable loses its entry, and
    /// one whose slug changed is reloaded, so its frame documents name the new slug.
    pub async fn apply_tenants(&self, delivery: &ConfigDelivery) -> Result<(), BoxError> {
        let _init = self.inner.init.lock().await;
        let Some(registry) = self.inner.registry.get() else {
            return Ok(());
        };
        registry
            .apply(delivery, |current, _| async move {
                let now: HashMap<TenantId, String> = self.inner.store.tenants().into_iter().collect();
                let mut next = Index::new();
                for (tenant, entry) in current.iter() {
                    match now.get(tenant) {
                        None => {}
                        Some(slug) if *slug == entry.slug => {
                            next.insert(*tenant, entry.clone());
                        }
                        Some(_) => {
                            if let Some((slug, installs)) = self.inner.store.load(*tenant).await? {
                                next.insert(*tenant, Arc::new(TenantIndex::new(&slug, &installs)));
                            }
                        }
                    }
                }
                metrics().entries(Self::entries_count(&next));
                Ok::<_, StoreError>(next)
            })
            .await?;
        Ok(())
    }

    /// The `setting-platform-values` handler (C9): decides "off" again; when that or the origin
    /// changed since the last decision, every tenant's shells are told to re-read their manifest.
    /// It returns whether it told them.
    pub async fn apply_origin(&self) -> Result<bool, BoxError> {
        let now = self.origin();
        let changed = {
            let mut last = self.last_origin();
            let changed = last.as_ref().is_some_and(|before| *before != now);
            if last.is_some() {
                *last = Some(now.clone());
            }
            changed
        };
        if !changed {
            return Ok(false);
        }
        if let Some(notifier) = &self.inner.notifier {
            let sent = notifier.notify().await?;
            tracing::info!(
                tenants = sent,
                on = now.is_some(),
                "the isolated module UI origin changed"
            );
        }
        Ok(true)
    }

    /// Adds the handlers to `dispatcher`: `tenant-modules`, `tenants`, `setting-platform-values`
    /// and [`RELOAD`] (which only the realtime hub acts on; registering it here puts it among the
    /// names the hub follows).
    ///
    /// Each handler only queues its delivery for this index's one worker, which applies them in
    /// order (rule 3: the index changes only from these deliveries). The dispatcher hands a
    /// delivery to its handlers one after another, so a store read here would hold back every
    /// later handler, authorization's among them; queued, it holds back none. A `tenant-modules`
    /// change that changes what a tenant's manifest lists sends that tenant one [`RELOAD`] once
    /// applied, so a shell that re-read its manifest before the worker ran reads it again.
    pub fn follow(&self, dispatcher: ConfigDispatcher) -> ConfigDispatcher {
        let modules = self.clone();
        let tenants = self.clone();
        let origin = self.clone();
        dispatcher
            .on(TENANT_MODULES, move |delivery| {
                modules.queue(Job::Modules(delivery));
                async { Ok(()) }
            })
            .on(TENANTS, move |delivery| {
                tenants.queue(Job::Tenants(delivery));
                async { Ok(()) }
            })
            .on(kn_settings::SETTING_PLATFORM_VALUES, move |_delivery| {
                origin.queue(Job::Origin);
                async { Ok(()) }
            })
            .on(RELOAD, |_delivery| async { Ok(()) })
    }

    /// How many `tenant-modules` change deliveries (not reloads) the worker has finished, applied
    /// or failed. Only for tests to observe that the index caught up with the events published so
    /// far: the worker applies them after the dispatcher returned.
    pub fn changes_applied(&self) -> u64 {
        self.inner.changes_applied.load(Ordering::SeqCst)
    }

    /// Hands `job` to the worker, started on the first job. The worker holds the index weakly,
    /// so it ends once the index is dropped.
    fn queue(&self, job: Job) {
        let jobs = self.inner.jobs.get_or_init(|| {
            let (send, mut receive) = tokio::sync::mpsc::unbounded_channel::<Job>();
            let inner: Weak<Inner> = Arc::downgrade(&self.inner);
            tokio::spawn(async move {
                while let Some(job) = receive.recv().await {
                    let Some(inner) = inner.upgrade() else {
                        return;
                    };
                    IsolatedUi { inner }.run(job).await;
                }
            });
            send
        });
        // The worker ends only with the index, which this call holds.
        let _ = jobs.send(job);
    }

    /// The worker's step: one queued delivery. A failure is logged; the index stays as it was.
    async fn run(&self, job: Job) {
        let result = match job {
            Job::Modules(delivery) => {
                let result = self.apply_and_tell(&delivery).await;
                if !delivery.is_reloaded() && delivery.requested_reload().is_none() {
                    self.inner.changes_applied.fetch_add(1, Ordering::SeqCst);
                }
                result
            }
            Job::Tenants(delivery) => self.apply_tenants(&delivery).await,
            Job::Origin => self.apply_origin().await.map(|_| ()),
        };
        if let Err(error) = result {
            tracing::warn!(%error, "the isolated module UI index kept its last state");
        }
    }

    /// [`IsolatedUi::apply`], then one [`RELOAD`] for the named tenant when its manifest members
    /// changed.
    async fn apply_and_tell(&self, delivery: &ConfigDelivery) -> Result<(), BoxError> {
        let tenant = match delivery.requested_reload() {
            Some(reload) => reload.tenant(),
            None if delivery.is_reloaded() => None,
            None => delivery.tenant(),
        };
        let entry = |tenant| self.index().and_then(|index| index.get(&tenant).cloned());
        let before = tenant.and_then(entry);
        self.apply(delivery).await?;
        let Some(tenant) = tenant else {
            return Ok(());
        };
        let after = entry(tenant);
        let same = match (&before, &after) {
            (Some(b), Some(a)) => b.serves_as(a),
            (None, None) => true,
            (Some(e), None) | (None, Some(e)) => e.is_empty(),
        };
        if !same && let Some(notifier) = &self.inner.notifier {
            notifier.notify_tenant(tenant).await?;
        }
        Ok(())
    }

    /// The startup task [`STARTUP`].
    pub fn startup(&self) -> StartupTask {
        let ui = self.clone();
        StartupTask::new(STARTUP, move || {
            let ui = ui.clone();
            async move { ui.load().await.map_err(BoxError::from) }
        })
    }

    /// What `(tenant, slug, module_id, ui_sha256, file)` names, from memory alone. The path is
    /// compared with the stored key byte for byte: nothing is decoded.
    pub fn lookup(&self, tenant: TenantId, slug: &str, module_id: &str, ui_sha256: &str, file: &str) -> Lookup {
        if self.origin().is_none() {
            return Lookup::NotFound;
        }
        let Some(index) = self.index() else {
            return Lookup::NotLoaded;
        };
        let Some(entry) = index.get(&tenant).filter(|entry| entry.slug == slug) else {
            return Lookup::NotFound;
        };
        match entry
            .pair(module_id, ui_sha256)
            .and_then(|version| version.files.get(file))
        {
            Some(found) => Lookup::Found(found.clone()),
            None => Lookup::NotFound,
        }
    }

    /// The answer to one request of `tenant` (Annex A).
    pub async fn answer(
        &self,
        tenant: TenantId,
        slug: &str,
        module_id: &str,
        ui_sha256: &str,
        file: &str,
        headers: &HeaderMap,
    ) -> Response {
        let found = match self.lookup(tenant, slug, module_id, ui_sha256, file) {
            Lookup::Found(found) => found,
            Lookup::NotFound => return miss(),
            Lookup::NotLoaded => return unavailable(),
        };
        match found {
            IsolatedFile::Frame(frame) => {
                let etag = format!("\"{}\"", frame.sha256);
                let kind = Kind {
                    content_type: HTML,
                    cache: "no-cache",
                    script_hashes: Some(&frame.script_hashes),
                };
                if not_modified(headers, &etag) {
                    metrics().file(Outcome::NotModified);
                    return file_response(StatusCode::NOT_MODIFIED, None, &etag, &kind);
                }
                metrics().file(Outcome::Served);
                file_response(StatusCode::OK, Some(Bytes::from(frame.document.clone())), &etag, &kind)
            }
            IsolatedFile::Asset { sha256 } => {
                let etag = format!("\"{sha256}\"");
                let kind = Kind {
                    content_type: JAVASCRIPT,
                    cache: IMMUTABLE,
                    script_hashes: None,
                };
                if not_modified(headers, &etag) {
                    metrics().file(Outcome::NotModified);
                    return file_response(StatusCode::NOT_MODIFIED, None, &etag, &kind);
                }
                let flight = format!("tenant:{tenant}:{sha256}");
                let read = self.inner.store.blob(tenant, sha256.clone()).boxed();
                match self.inner.files.bytes_with(&flight, &sha256, read).await {
                    Ok(Some(bytes)) => {
                        metrics().file(Outcome::Served);
                        file_response(StatusCode::OK, Some(bytes), &etag, &kind)
                    }
                    // The install left before this process's index heard of it.
                    Ok(None) => miss(),
                    Err(error) => {
                        tracing::warn!(error = %error, "an isolated module UI file could not be read");
                        unavailable()
                    }
                }
            }
        }
    }
}

struct Kind<'a> {
    content_type: &'static str,
    cache: &'static str,
    script_hashes: Option<&'a str>,
}

fn allow_origin(headers: &mut HeaderMap) {
    headers.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, HeaderValue::from_static("*"));
}

fn file_response(status: StatusCode, body: Option<Bytes>, etag: &str, kind: &Kind<'_>) -> Response {
    let length = body.as_ref().map(Bytes::len);
    let mut response = match body {
        Some(body) => (status, body).into_response(),
        None => status.into_response(),
    };
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(kind.content_type));
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static(kind.cache));
    if let Ok(etag) = HeaderValue::from_str(etag) {
        headers.insert(header::ETAG, etag);
    }
    headers.insert(header::ACCEPT_RANGES, HeaderValue::from_static("none"));
    if let Some(length) = length {
        headers.insert(header::CONTENT_LENGTH, HeaderValue::from(length));
    }
    if let Some(hashes) = kind.script_hashes.and_then(|h| HeaderValue::from_str(h).ok()) {
        headers.insert(SCRIPT_HASHES, hashes);
    }
    allow_origin(headers);
    response
}

fn no_store(status: StatusCode, retry: bool) -> Response {
    let mut response = status.into_response();
    let headers = response.headers_mut();
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    if retry {
        headers.insert(header::RETRY_AFTER, HeaderValue::from_static("5"));
    }
    allow_origin(headers);
    response
}

fn miss() -> Response {
    metrics().file(Outcome::NotFound);
    no_store(StatusCode::NOT_FOUND, false)
}

fn unavailable() -> Response {
    metrics().file(Outcome::Unavailable);
    no_store(StatusCode::SERVICE_UNAVAILABLE, true)
}

/// The parts of the raw request path `/{slug}/module-ui/{moduleId}/{uiSha256}/{file}`, nothing
/// percent-decoded: a `%` form never names a stored file (Annex A).
pub fn split(path: &str) -> Option<(&str, &str, &str, &str)> {
    let rest = path.strip_prefix('/')?;
    let (slug, rest) = rest.split_once('/')?;
    let rest = rest.strip_prefix(SEGMENT)?.strip_prefix('/')?;
    let (module_id, rest) = rest.split_once('/')?;
    let (ui_sha256, file) = rest.split_once('/')?;
    Some((slug, module_id, ui_sha256, file))
}

impl IsolatedUi {
    /// The answer to the raw request path `path` of `tenant`, whose slug is `slug`: the path's
    /// slug must be the tenant's.
    pub async fn answer_path(&self, tenant: TenantId, slug: &str, path: &str, headers: &HeaderMap) -> Response {
        match split(path) {
            Some((named, module_id, ui_sha256, file)) if named == slug => {
                self.answer(tenant, slug, module_id, ui_sha256, file, headers).await
            }
            _ => miss(),
        }
    }
}

/// `GET /{slug}/module-ui/{moduleId}/{uiSha256}/{file}`; `HEAD` answers the same headers. The
/// tenant is the edge's assertion's (`tid`), and the path's slug must be its slug. The raw path
/// is matched, never the decoded one.
async fn file(State(ui): State<IsolatedUi>, head: RequestHead) -> Response {
    let Some(auth) = &ui.inner.auth else {
        return miss();
    };
    let Ok((tenant, _assertion)) = auth.asserted_tenant(&head) else {
        return miss();
    };
    ui.answer_path(tenant.id, &tenant.slug, head.uri.path(), &head.headers)
        .await
}

/// Adds the route.
pub fn add<S>(routes: Routes<S>) -> Routes<S>
where
    S: Clone + Send + Sync + 'static,
    IsolatedUi: axum::extract::FromRef<S>,
{
    routes.get(PATH, file)
}

// ---- The manifest's port (C9) ----

impl IsolatedModules for IsolatedUi {
    fn installed<'a>(
        &'a self,
        tx: &'a mut TenantTx<'_>,
        slug: &'a str,
    ) -> BoxFuture<'a, Result<Vec<IsolatedInstall>, String>> {
        Box::pin(async move {
            let Some(origin) = self.origin() else {
                return Ok(Vec::new());
            };
            let tenant = tx.tenant();
            let rows: Vec<(Uuid, String, String, String, String, Uuid)> = sqlx::query_as(MANIFEST_INSTALLS)
                .bind(tenant.as_uuid())
                .fetch_all(tx.conn())
                .await
                .map_err(|e| e.to_string())?;
            let index = self.index().unwrap_or_default();
            let Some(entry) = index.get(&tenant) else {
                return Ok(Vec::new());
            };
            Ok(rows
                .into_iter()
                .filter_map(|(install_id, module_id, version, name, status, version_id)| {
                    let ui = entry.install(install_id).filter(|ui| ui.version_id == version_id)?;
                    Some(IsolatedInstall {
                        install_id,
                        frames: format!("{origin}/{slug}/{SEGMENT}/{module_id}/{}/frames/", ui.ui_sha256),
                        module_id,
                        version,
                        name,
                        status,
                        blocks: ui.blocks.clone(),
                    })
                })
                .collect())
        })
    }
}

// ---- Metrics (C20): no tenant or module label ----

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

/// The labels of `kn_module_isolated_ui_files_total`: `outcome` alone.
pub fn file_labels(outcome: Outcome) -> [KeyValue; 1] {
    [KeyValue::new("outcome", outcome.as_str())]
}

/// The instruments' names.
pub const FILES_METRIC: &str = "kn.module.isolated_ui.files";
/// The index gauge's name.
pub const ENTRIES_METRIC: &str = "kn.module.isolated_ui.index_entries";

struct Metrics {
    files: Counter<u64>,
    entries: opentelemetry::metrics::Gauge<u64>,
}

impl Metrics {
    fn file(&self, outcome: Outcome) {
        self.files.add(1, &file_labels(outcome));
    }

    fn entries(&self, count: usize) {
        self.entries.record(count as u64, &[]);
    }
}

fn metrics() -> &'static Metrics {
    static METRICS: OnceLock<Metrics> = OnceLock::new();
    METRICS.get_or_init(|| {
        let meter = opentelemetry::global::meter("kn-core");
        Metrics {
            files: meter
                .u64_counter(FILES_METRIC)
                .with_description("Isolated module UI file requests by outcome (kn-dev spec p4/14 C20).")
                .build(),
            entries: meter
                .u64_gauge(ENTRIES_METRIC)
                .with_description("Installs in this process's isolated module UI index (kn-dev spec p4/14 C20).")
                .build(),
        }
    })
}

#[cfg(test)]
mod tests;
