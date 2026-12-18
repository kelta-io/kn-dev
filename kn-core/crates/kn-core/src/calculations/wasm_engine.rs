//! The wasm engine of calculation kinds (kn-dev spec p10/06 R2, R3, R14): a kind's
//! `engine: {type: wasm, capability}` names a `calculators[]` entry of the install of the module
//! that owns the kind (`module:<id>`). The install's stored version gives the component (its
//! `wasmComponents[]` path and pinned digest); the bytes are read from the version store, checked
//! against the digest, compiled once per digest on the compile pool and run in the sandbox under
//! the tenant's `wasm.*` limits and share. A run in flight keeps the digest it recorded: after a
//! module upgrade the new digest is a different engine, and a run that pinned the old version reopens its retained artifact.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use core_modules::fetch::Kind as FileKind;
use core_modules::store::{BLOB_READ, ModuleBlobs, platform, tenant};
use core_tenancy::registry::TenantRegistry;
use core_wasm::{CalculationVerdict, Calculator, CalculatorCall, Digest, Limits, Requested, Sandbox};
use futures::future::BoxFuture;
use kn_db::{Db, TenantId};
use kn_settings::Settings;
use serde_json::Value;
use uuid::Uuid;

use super::{Engine, Engines, Verdict};

/// The compiled calculators held at most; the oldest entry goes first.
const KEPT: usize = 64;

/// Engines of `{type: wasm}` kinds.
pub struct WasmEngines {
    db: Db,
    blobs: Arc<dyn ModuleBlobs>,
    tenants: TenantRegistry,
    sandbox: Arc<Sandbox>,
    settings: Settings,
    compiled: Mutex<Vec<(Digest, Arc<Calculator>)>>,
}

/// What an install's version says about one calculator.
struct Found {
    version: Uuid,
    module_version: String,
    path: String,
    sha256: String,
    fuel: Option<u64>,
    memory_mib: Option<u64>,
    timeout_ms: Option<u64>,
}

impl WasmEngines {
    /// The engines over the process's stores and sandbox.
    pub fn new(
        db: Db,
        blobs: Arc<dyn ModuleBlobs>,
        tenants: TenantRegistry,
        sandbox: Arc<Sandbox>,
        settings: Settings,
    ) -> Arc<Self> {
        Arc::new(Self {
            db,
            blobs,
            tenants,
            sandbox,
            settings,
            compiled: Mutex::new(Vec::new()),
        })
    }

    /// The calculator `capability` of the enabled install of `module`, from its stored manifest.
    async fn find(&self, tenant: TenantId, module: &str, capability: &str, pinned: Option<Uuid>) -> Option<Found> {
        let scope = self.tenants.get(tenant)?.scope();
        let mut tx = self
            .db
            .begin_tenant_read(&scope, kn_db::NodeBinding::root("kn-core:calculations/wasm_engine"))
            .await
            .ok()?;
        let install = core_modules::installs::store::by_module(&mut tx, module, false)
            .await
            .ok()??;
        if !install.enabled {
            return None;
        }
        let version = pinned.or(install.tenant_version_id).or(install.registry_version_id)?;
        let stored = match tenant::get(&mut tx, version, true).await.ok()? {
            Some(found) => found,
            None => {
                tx.commit().await.ok()?;
                let mut platform_tx = self.db.begin_platform_read(BLOB_READ).await.ok()?;
                let found = platform::get(&mut platform_tx, version, true).await.ok()??;
                platform_tx.commit().await.ok()?;
                found
            }
        };
        let manifest = stored.manifest?;
        if manifest.get("id").and_then(Value::as_str) != Some(module) {
            return None;
        }
        let module_version = manifest.get("version").and_then(Value::as_str)?.to_owned();
        let entry = manifest
            .get("calculators")?
            .as_array()?
            .iter()
            .find(|c| c.get("key").and_then(Value::as_str) == Some(capability))?;
        let component = entry.pointer("/wasm/component")?.as_str()?;
        let code = manifest
            .get("wasmComponents")?
            .as_array()?
            .iter()
            .find(|c| c.get("key").and_then(Value::as_str) == Some(component))?;
        Some(Found {
            version,
            module_version,
            path: code.get("path")?.as_str()?.to_owned(),
            sha256: code.get("sha256")?.as_str()?.to_ascii_lowercase(),
            fuel: code.pointer("/limits/fuel").and_then(Value::as_u64),
            memory_mib: code.pointer("/limits/memoryMiB").and_then(Value::as_u64),
            timeout_ms: entry.get("timeoutMs").and_then(Value::as_u64),
        })
    }

    /// The compiled calculator for `found`, compiled now when this process has not.
    async fn code(&self, tenant: TenantId, found: &Found) -> Option<Arc<Calculator>> {
        let digest = parse_digest(&found.sha256)?;
        if let Some(code) = self.held(&digest) {
            return Some(code);
        }
        let scope = self.tenants.get(tenant)?.scope();
        let bytes = core_modules::store::file(
            &self.db,
            self.blobs.as_ref(),
            &scope,
            found.version,
            FileKind::Wasm,
            &found.path,
        )
        .await
        .ok()??;
        let view = match self.settings.tenant(tenant).await {
            Ok(view) => view,
            Err(_) => self.settings.platform(),
        };
        let caps = core_modules::wasm_settings::static_caps(&view);
        let sandbox = Arc::clone(&self.sandbox);
        let compiled = self
            .sandbox
            .on_compile_pool(move || sandbox.compile_calculator(&bytes, &digest, caps))
            .await?;
        match compiled {
            Ok(code) => {
                let mut held = self.compiled.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                if held.len() >= KEPT {
                    held.remove(0);
                }
                held.push((digest, Arc::clone(&code)));
                Some(code)
            }
            Err(error) => {
                tracing::warn!(sha256 = %found.sha256, error = %error, "calculator compile failed");
                None
            }
        }
    }

    fn held(&self, digest: &Digest) -> Option<Arc<Calculator>> {
        self.compiled
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .find(|(d, _)| d == digest)
            .map(|(_, code)| Arc::clone(code))
    }
}

fn parse_digest(hex: &str) -> Option<Digest> {
    if hex.len() != 64 || !hex.is_ascii() {
        return None;
    }
    let mut digest = [0_u8; 32];
    for (n, byte) in digest.iter_mut().enumerate() {
        *byte = u8::from_str_radix(hex.get(n * 2..n * 2 + 2)?, 16).ok()?;
    }
    Some(digest)
}

impl Engines for WasmEngines {
    fn engine<'a>(
        &'a self,
        tenant: TenantId,
        engine: &'a Value,
        recorded: Option<&'a Value>,
    ) -> BoxFuture<'a, Option<Arc<dyn Engine>>> {
        Box::pin(async move {
            let descriptor = recorded
                .filter(|record| record.get("moduleVersionId").is_some())
                .unwrap_or(engine);
            if descriptor.get("type").and_then(Value::as_str) != Some("wasm") {
                return None;
            }
            let module = descriptor.get("owner")?.as_str()?.strip_prefix("module:")?;
            let capability = descriptor.get("capability")?.as_str()?;
            let pinned = match recorded.and_then(|record| record.get("moduleVersionId")) {
                Some(id) => Some(id.as_str()?.parse::<Uuid>().ok()?),
                None => None,
            };
            let found = self.find(tenant, module, capability, pinned).await?;
            if recorded
                .and_then(|record| record.get("digest"))
                .and_then(Value::as_str)
                .is_some_and(|digest| digest != found.sha256)
            {
                return None;
            }
            let code = self.code(tenant, &found).await?;
            Some(Arc::new(WasmEngine {
                sandbox: Arc::clone(&self.sandbox),
                settings: self.settings.clone(),
                tenant,
                code,
                found,
            }) as Arc<dyn Engine>)
        })
    }
}

struct WasmEngine {
    sandbox: Arc<Sandbox>,
    settings: Settings,
    tenant: TenantId,
    code: Arc<Calculator>,
    found: Found,
}

impl Engine for WasmEngine {
    fn digest(&self) -> String {
        self.found.sha256.clone()
    }

    fn module_version(&self) -> Option<String> {
        Some(self.found.module_version.clone())
    }

    fn module_version_id(&self) -> Option<Uuid> {
        Some(self.found.version)
    }

    fn calculate<'a>(&'a self, input: &'a str, timeout: Duration) -> BoxFuture<'a, Verdict> {
        Box::pin(async move {
            let view = match self.settings.tenant(self.tenant).await {
                Ok(view) => view,
                Err(_) => self.settings.platform(),
            };
            let asked = u64::try_from(timeout.as_millis()).unwrap_or(u64::MAX);
            let requested = Requested {
                fuel: self.found.fuel,
                memory_mib: self.found.memory_mib,
                timeout_ms: Some(self.found.timeout_ms.map_or(asked, |own| own.min(asked))),
            };
            let limits = Limits::effective(&core_modules::wasm_settings::call(&view), &requested, None);
            let share = core_modules::wasm_settings::share(&view, self.tenant.as_uuid());
            let report = self
                .sandbox
                .calculate(
                    &self.code,
                    CalculatorCall {
                        input: input.to_owned(),
                        limits,
                        share,
                    },
                )
                .await;
            match report.outcome {
                Ok(CalculationVerdict::Ok(text)) => match serde_json::from_str::<Value>(&text) {
                    Ok(value) => Verdict::Ok(value),
                    Err(_) => Verdict::Failed("invalid-verdict".to_owned()),
                },
                Ok(CalculationVerdict::Refused { code, cause }) => Verdict::Refused { code, cause },
                Err(failure) => Verdict::Failed(failure.reason().to_owned()),
            }
        })
    }
}
