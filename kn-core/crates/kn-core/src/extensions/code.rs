//! A binding's code (kn-dev spec p4/11 → Compilation, caching and consistency across replicas):
//! read from slice 01's store, checked against its pinned digest, compiled once per process on
//! the compile pool, and kept in the compiled cache.
//!
//! - The bytes come from [`ComponentSource::load`]: a tenant's own version in a `TenantTx` of
//!   the binding's tenant (its own, never the write's), a registry version's blob through the
//!   labelled platform read. Only a binding names a version to load.
//! - `core-wasm` recomputes the `sha256` of every load. A mismatch is never run: it is logged at
//!   `error` and counted (`kn.wasm.compiles{outcome="digest"}`).
//! - Nothing compiled is ever written or shared between processes; the cache's keys are content
//!   digests, so it needs no invalidation.

use std::sync::Arc;
use std::time::Instant;

use bytes::Bytes;
use core_model::ModuleBinding;
use core_modules::fetch::Kind as FileKind;
use core_modules::store::ModuleBlobs;
use core_tenancy::registry::TenantRegistry;
use core_wasm::{Cache, CacheLimits, CompileError, Compiled, Declared, Digest, Key, Miss, Sandbox, StaticCaps};
use futures::future::BoxFuture;
use kn_db::{Db, TenantId};
use tracing::Instrument as _;
use uuid::Uuid;

use super::telemetry::Metrics;

/// Where a binding's bytes are read (slice 01's version-file call, spec p4/01 C15).
pub trait ComponentSource: Send + Sync + 'static {
    /// The code at `path` of stored version `version`, read for `tenant`; `None` when the
    /// version or the file is gone.
    fn load<'a>(
        &'a self,
        tenant: TenantId,
        version: Uuid,
        path: &'a str,
    ) -> BoxFuture<'a, Result<Option<Bytes>, String>>;
}

/// The stored versions of slice 01.
pub struct StoredComponents {
    db: Db,
    blobs: Arc<dyn ModuleBlobs>,
    tenants: TenantRegistry,
}

impl std::fmt::Debug for StoredComponents {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StoredComponents").finish_non_exhaustive()
    }
}

impl StoredComponents {
    /// The source over `db` and `blobs`, resolving a tenant's scope from `tenants`.
    pub fn new(db: Db, blobs: Arc<dyn ModuleBlobs>, tenants: TenantRegistry) -> Self {
        Self { db, blobs, tenants }
    }
}

impl ComponentSource for StoredComponents {
    fn load<'a>(
        &'a self,
        tenant: TenantId,
        version: Uuid,
        path: &'a str,
    ) -> BoxFuture<'a, Result<Option<Bytes>, String>> {
        Box::pin(async move {
            let Some(found) = self.tenants.get(tenant) else {
                return Ok(None);
            };
            core_modules::store::file(
                &self.db,
                self.blobs.as_ref(),
                &found.scope(),
                version,
                FileKind::Wasm,
                path,
            )
            .await
            .map_err(|e| e.to_string())
        })
    }
}

/// Why code could not be made ready.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CodeError {
    /// The stored bytes fail their pinned digest, or the pin is no digest: `unavailable`.
    Digest,
    /// The code is gone, or its store could not be read: `unavailable`.
    Unavailable(String),
    /// The check or the engine refused it. It passed its plan, so the engine changed since:
    /// `unavailable` until an upgrade.
    Invalid(String),
}

impl CodeError {
    /// The `outcome` label of `kn.wasm.compiles`.
    pub fn outcome(&self) -> &'static str {
        match self {
            Self::Digest => "digest",
            Self::Unavailable(_) => "unavailable",
            Self::Invalid(_) => "invalid",
        }
    }
}

/// What a bundle's compile on the engine needs beside the code: its limits
/// (`wasm.compile.fuel`, `wasm.compile.max-bytecode-bytes`) and the tenant's share the sandboxed
/// call is charged to.
#[derive(Clone, Copy, Debug)]
pub struct Bundle {
    /// The compile's limits.
    pub limits: core_wasm::js::BundleLimits,
    /// The tenant's share.
    pub share: core_wasm::Share,
}

/// The pinned digest of `binding`'s code.
pub fn digest_of(binding: &ModuleBinding) -> Option<Digest> {
    let hex = binding.sha256.as_str();
    if hex.len() != 64 || !hex.is_ascii() {
        return None;
    }
    let mut digest = [0_u8; 32];
    for (n, byte) in digest.iter_mut().enumerate() {
        *byte = u8::from_str_radix(hex.get(n * 2..n * 2 + 2)?, 16).ok()?;
    }
    Some(digest)
}

/// The compiled code of one process.
pub struct Code {
    sandbox: Arc<Sandbox>,
    cache: Cache<Arc<Compiled>, CodeError>,
    source: Arc<dyn ComponentSource>,
    metrics: Metrics,
}

impl std::fmt::Debug for Code {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Code")
            .field("cached_bytes", &self.cache.bytes())
            .finish_non_exhaustive()
    }
}

impl Code {
    /// The code of `sandbox`, read from `source`.
    pub fn new(sandbox: Arc<Sandbox>, source: Arc<dyn ComponentSource>, metrics: Metrics) -> Self {
        Self {
            cache: Cache::new(Arc::new(core_wasm::SystemClock::default())),
            sandbox,
            source,
            metrics,
        }
    }

    /// The sandbox the code is compiled for.
    pub fn sandbox(&self) -> &Arc<Sandbox> {
        &self.sandbox
    }

    /// The compiled bytes held now.
    pub fn cached_bytes(&self) -> u64 {
        self.cache.bytes()
    }

    fn key(&self, binding: &ModuleBinding) -> Option<Key> {
        Some(Key {
            code: digest_of(binding)?,
            engine: *self.sandbox.fingerprint(),
            // A bundle's bytecode is the engine's: another engine is another entry.
            js_engine: binding
                .javascript
                .then(|| core_wasm::js::check_engine().unwrap_or_default()),
        })
    }

    /// `binding`'s code if this process has compiled it. Holding it pins it.
    pub fn cached(&self, binding: &ModuleBinding) -> Option<Arc<Compiled>> {
        self.cache.get(&self.key(binding)?).map(|found| Arc::clone(&*found))
    }

    /// `binding`'s code, compiled now if this process has not: one compile per digest, on the
    /// compile pool, charged to `tenant`. The compile runs to its end even when the caller stops
    /// waiting.
    ///
    /// # Errors
    /// [`Miss`]: the tenant's compile rate, the code's own failure, or a compile that was lost.
    pub async fn ensure(
        &self,
        tenant: TenantId,
        binding: &ModuleBinding,
        limits: CacheLimits,
        caps: StaticCaps,
        bundle: Bundle,
    ) -> Result<Arc<Compiled>, Miss<CodeError>> {
        let Some(key) = self.key(binding) else {
            return Err(Miss::Failed(CodeError::Digest));
        };
        if let Some(found) = self.cache.get(&key) {
            return Ok(Arc::clone(&*found));
        }
        let sandbox = Arc::clone(&self.sandbox);
        let source = Arc::clone(&self.source);
        let metrics = self.metrics.clone();
        let (version, path, world, javascript) = (
            binding.version_id,
            binding.path.clone(),
            binding.spec.world.clone(),
            binding.javascript,
        );
        let (module, sha256) = (binding.module.clone(), binding.sha256.clone());
        let pinned = key.code;
        let compiled = self
            .cache
            .get_or_compile(key, tenant.as_uuid(), limits, move || {
                // The compile future is instrumented, never entered: a guard held across `.await`
                // leaves the span current on the worker thread, and every span opened there later
                // (an all-in-one edge's request span) would join its trace.
                let span = tracing::info_span!(
                    "wasm.compile",
                    kn.tenant_id = %tenant.as_uuid(),
                    kn.module.id = %module,
                    kn.wasm.code.sha256 = %sha256,
                );
                async move {
                    let started = Instant::now();
                    let result = async {
                        let bytes = source
                            .load(tenant, version, &path)
                            .await
                            .map_err(CodeError::Unavailable)?
                            .ok_or_else(|| CodeError::Unavailable("the stored version has no such code".into()))?;
                        if javascript {
                            // The engine's `compile`, a sandboxed call under the compile limits.
                            return sandbox
                                .compile_bundle(&bytes, &pinned, &world, bundle.limits, bundle.share)
                                .await
                                .map_err(|error| match error {
                                    CompileError::Digest => CodeError::Digest,
                                    other => CodeError::Invalid(other.to_string()),
                                });
                        }
                        let pool = Arc::clone(&sandbox);
                        let compiled = sandbox
                            .on_compile_pool(move || {
                                let declared = Declared {
                                    world: &world,
                                    kind: core_wasm::Kind::Component,
                                    caps,
                                };
                                pool.compile(&bytes, &pinned, &declared)
                            })
                            .await
                            .ok_or_else(|| CodeError::Unavailable("the compile pool is gone".into()))?;
                        compiled.map_err(|error| match error {
                            CompileError::Digest => CodeError::Digest,
                            other => CodeError::Invalid(other.to_string()),
                        })
                    }
                    .await;
                    let outcome = match &result {
                        Ok(_) => "ok",
                        Err(error) => {
                            match error {
                                CodeError::Digest => tracing::error!(
                                    module = %module,
                                    sha256 = %sha256,
                                    "stored wasm code fails its pinned digest; it is never run"
                                ),
                                other => tracing::warn!(module = %module, sha256 = %sha256, error = ?other, "wasm compile failed"),
                            }
                            error.outcome()
                        }
                    };
                    metrics.compiled(outcome, started.elapsed());
                    result.map(|compiled| {
                        let bytes = u64::try_from(compiled.bytes()).unwrap_or(u64::MAX);
                        (compiled, bytes)
                    })
                }
                .instrument(span)
            })
            .await;
        if matches!(compiled, Err(Miss::Limited)) {
            self.metrics.compiled("limited", std::time::Duration::ZERO);
        }
        self.metrics.cache_bytes(self.cache.bytes());
        compiled.map(|found| Arc::clone(&*found))
    }
}

#[cfg(test)]
pub(crate) mod testing {
    use std::collections::BTreeMap;
    use std::sync::Mutex;

    use super::*;

    /// A source that serves bytes held in memory, by path, and counts its loads.
    #[derive(Default)]
    pub(crate) struct MemoryComponents {
        files: Mutex<BTreeMap<String, Bytes>>,
        loads: std::sync::atomic::AtomicU64,
    }

    impl MemoryComponents {
        pub(crate) fn put(&self, path: &str, bytes: impl Into<Bytes>) {
            self.files
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .insert(path.to_owned(), bytes.into());
        }

        pub(crate) fn loads(&self) -> u64 {
            self.loads.load(std::sync::atomic::Ordering::Relaxed)
        }
    }

    impl ComponentSource for MemoryComponents {
        fn load<'a>(&'a self, _: TenantId, _: Uuid, path: &'a str) -> BoxFuture<'a, Result<Option<Bytes>, String>> {
            self.loads.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let found = self
                .files
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .get(path)
                .cloned();
            Box::pin(async move { Ok(found) })
        }
    }
}
