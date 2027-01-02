//! JavaScript bundles (spec p4/11 → JavaScript): kn's own engine component `kn-js-engine`
//! (kn-sdk-rust), vendored at `engine/kn-js-engine.wasm` and pinned by its `sha256`.
//!
//! - **The vendored engine is checked at startup.** [`check_engine`] recomputes its digest; a
//!   mismatch refuses to start. CI's `Guards` job checks it equals the digest
//!   `kn-sdk-rust/crates/kn-js-engine` commits, and its `Wasm guests` job rebuilds the engine from
//!   that source (twice) and compares, so a swapped binary cannot pass review as a binary diff.
//! - **The engine is a guest like any other.** It is compiled once per process, on the compile
//!   pool, when the first bundle needs it, and linked through the same allow-listed linker. It
//!   gets no host function a module's component does not get.
//! - **A bundle's compile is a sandboxed engine call** ([`Sandbox::compile_bundle`]) under its
//!   own limits: `wasm.compile.fuel`, the memory hard cap and `wasm.compile.max-bytecode-bytes`.
//!   It yields QuickJS bytecode, held only in the compiled cache.
//! - **A bundle's call** copies the bytecode into a fresh engine instance. The engine sets no
//!   QuickJS memory limit: the `ResourceLimiter` is the only memory cap.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use wasmtime::Store;
use wasmtime::component::{Component, ComponentExportIndex, ComponentType, Instance, InstancePre, Lift};

use crate::call::{Entry, RawDelete, RawProblem, RawSave, change, classify, many, one, store};
use crate::caps;
use crate::check::{Code, Declared, Kind, Refusal, check};
use crate::compile::{CompileError, Compiled, Digest, sha256};
use crate::engine::Sandbox;
use crate::limits::{Limits, Share};
use crate::state::{Logs, NoReads, SharedLogs, State};
use crate::types::{Failure, Verdict, Write};

/// The vendored engine.
pub const ENGINE: &[u8] = include_bytes!("../engine/kn-js-engine.wasm");
/// Its pinned `sha256`, lower-case hex.
pub const ENGINE_SHA256: &str = include_str!("../engine/kn-js-engine.wasm.sha256");

/// The functions a bundle may export.
pub const EXPORTS: [&str; 3] = ["beforeSave", "beforeDelete", "validate"];

/// The pinned digest of the vendored engine.
#[must_use]
pub fn engine_sha256() -> &'static str {
    ENGINE_SHA256.trim()
}

fn hex(digest: &Digest) -> String {
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The vendored engine's digest, recomputed.
///
/// # Errors
///
/// The two digests, when the vendored bytes are not the pinned ones.
pub fn check_engine() -> Result<Digest, String> {
    let actual = sha256(ENGINE);
    if hex(&actual) == engine_sha256() {
        Ok(actual)
    } else {
        Err(format!(
            "the vendored kn-js-engine.wasm is {}, not its pinned {}",
            hex(&actual),
            engine_sha256()
        ))
    }
}

/// The engine, compiled and linked once per process.
pub(crate) struct JsEngine {
    pub(crate) pre: InstancePre<State>,
    compile: ComponentExportIndex,
    before_save: ComponentExportIndex,
    before_delete: ComponentExportIndex,
    validate: ComponentExportIndex,
    pub(crate) script_compile: ComponentExportIndex,
    pub(crate) script_run: ComponentExportIndex,
    bytes: usize,
}

fn export(component: &Component, interface: &str, function: &str) -> Result<ComponentExportIndex, String> {
    let missing = || format!("the engine has no export {interface}.{function}");
    let instance = component
        .get_export_index(None, format!("kn:extension/{interface}@1.0.0"))
        .ok_or_else(missing)?;
    component
        .get_export_index(Some(&instance), function)
        .ok_or_else(missing)
}

impl JsEngine {
    fn build(sandbox: &Sandbox) -> Result<Self, String> {
        check_engine()?;
        let failed = |error: wasmtime::Error| format!("the JavaScript engine does not compile: {error:#}");
        let component = Component::new(sandbox.engine(), ENGINE).map_err(failed)?;
        let image = component.image_range();
        let bytes = (image.end as usize).saturating_sub(image.start as usize);
        Ok(Self {
            pre: sandbox.linker().instantiate_pre(&component).map_err(failed)?,
            compile: export(&component, "javascript", "compile")?,
            before_save: export(&component, "javascript", "before-save")?,
            before_delete: export(&component, "javascript", "before-delete")?,
            validate: export(&component, "javascript", "validate")?,
            script_compile: export(&component, "script", "compile")?,
            script_run: export(&component, "script", "run")?,
            bytes,
        })
    }
}

/// The engine's slot in a [`Sandbox`]: built once, on first use.
#[derive(Default)]
pub(crate) struct EngineSlot {
    built: tokio::sync::OnceCell<Result<Arc<JsEngine>, String>>,
}

#[derive(ComponentType, Lift)]
#[component(variant)]
enum RawJsError {
    #[component(name = "syntax")]
    Syntax(String),
    #[component(name = "exception")]
    Exception(String),
    #[component(name = "invalid-result")]
    InvalidResult(String),
}

#[derive(ComponentType, Lift)]
#[component(record)]
struct RawCompiled {
    bytecode: Vec<u8>,
    exports: Vec<String>,
}

/// An engine error of a call as its failure (→ Engine outcomes). The text is the guest's: it is
/// classified here and never returned.
fn js_failure(error: &RawJsError) -> (Failure, &'static str) {
    match error {
        RawJsError::InvalidResult(_) => (Failure::InvalidVerdict, "js-invalid-result"),
        RawJsError::Syntax(_) => (Failure::Trap, "js-syntax"),
        RawJsError::Exception(text) => {
            let text = text.to_ascii_lowercase();
            if text.contains("stack overflow") || text.contains("too much recursion") {
                (Failure::Stack, "js-stack-overflow")
            } else if text.contains("out of memory") {
                (Failure::Memory, "js-out-of-memory")
            } else {
                (Failure::Trap, "js-exception")
            }
        }
    }
}

/// A bundle's call on the engine: the bytecode and the `write` go in, the verdict or the engine's
/// error comes out.
pub(crate) async fn run_bundle(
    store: &mut Store<State>,
    instance: &Instance,
    code: &Compiled,
    bytecode: &Arc<Vec<u8>>,
    entry: Entry,
    write: Write,
    output_bytes: usize,
) -> wasmtime::Result<Result<Verdict, Failure>> {
    let bytes: &[u8] = bytecode.as_slice();
    let failed = |store: &mut Store<State>, error: &RawJsError| {
        let (failure, _) = js_failure(error);
        store.data_mut().failure.get_or_insert(failure);
        Err(failure)
    };
    match entry {
        Entry::BeforeSave => {
            let func = instance
                .get_typed_func::<(&[u8], Write), (Result<RawSave, RawJsError>,)>(&mut *store, &code.before_save)?;
            let (verdict,) = func.call_async(&mut *store, (bytes, write)).await?;
            Ok(match verdict {
                Ok(RawSave::Allow) => Ok(Verdict::Allow),
                Ok(RawSave::Change(json)) => change(&json, output_bytes),
                Ok(RawSave::Reject(problems)) => many(problems, output_bytes).map(Verdict::Reject),
                Ok(RawSave::Conflict(problem)) => one(problem, output_bytes).map(Verdict::Conflict),
                Err(error) => failed(store, &error),
            })
        }
        Entry::BeforeDelete => {
            let func = instance
                .get_typed_func::<(&[u8], Write), (Result<RawDelete, RawJsError>,)>(&mut *store, &code.before_delete)?;
            let (verdict,) = func.call_async(&mut *store, (bytes, write)).await?;
            Ok(match verdict {
                Ok(RawDelete::Allow) => Ok(Verdict::Allow),
                Ok(RawDelete::Reject(problems)) => many(problems, output_bytes).map(Verdict::Reject),
                Ok(RawDelete::Conflict(problem)) => one(problem, output_bytes).map(Verdict::Conflict),
                Err(error) => failed(store, &error),
            })
        }
        Entry::Validate => {
            let func = instance.get_typed_func::<(&[u8], Write), (Result<Vec<RawProblem>, RawJsError>,)>(
                &mut *store,
                &code.validate,
            )?;
            let (problems,) = func.call_async(&mut *store, (bytes, write)).await?;
            Ok(match problems {
                Ok(problems) => many(problems, output_bytes).map(Verdict::Problems),
                Err(error) => failed(store, &error),
            })
        }
    }
}

/// The limits of one bundle's compile.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BundleLimits {
    /// `wasm.compile.fuel`.
    pub fuel: u64,
    /// `wasm.compile.max-bytecode-bytes`.
    pub bytecode_bytes: u64,
}

impl Default for BundleLimits {
    fn default() -> Self {
        Self {
            fuel: 2_000_000_000,
            bytecode_bytes: 8_388_608,
        }
    }
}

fn refused(code: Code, detail: impl Into<String>) -> CompileError {
    CompileError::Refused(Refusal {
        code,
        detail: detail.into(),
    })
}

/// A guest's text for a refusal's detail: no control character, at most 1000 characters.
fn detail_text(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_control())
        .take(caps::MESSAGE_CHARS)
        .collect()
}

impl Sandbox {
    /// The engine, compiled on the compile pool the first time a bundle needs it.
    pub(crate) async fn js_engine(self: &Arc<Self>) -> Result<Arc<JsEngine>, CompileError> {
        let built = self
            .js
            .built
            .get_or_init(|| async {
                let sandbox = Arc::clone(self);
                match self.on_compile_pool(move || JsEngine::build(&sandbox)).await {
                    Some(built) => built.map(Arc::new),
                    None => Err("the compile pool is gone".to_owned()),
                }
            })
            .await;
        built.clone().map_err(CompileError::Engine)
    }

    /// Compiles the bundle `source` on the engine, in a sandboxed call charged to `share`: its
    /// digest, the static check (UTF-8, no `import` declaration, the world), then the engine's
    /// `compile` under `limits`. A syntax error, or a compile past its limits, is
    /// `WASM_COMPONENT_INVALID`; a bundle that exports none of `beforeSave`, `beforeDelete` and
    /// `validate` is `WASM_WORLD_MISMATCH`.
    ///
    /// # Errors
    ///
    /// [`CompileError`].
    pub async fn compile_bundle(
        self: &Arc<Self>,
        source: &[u8],
        pinned: &Digest,
        world: &str,
        limits: BundleLimits,
        share: Share,
    ) -> Result<Arc<Compiled>, CompileError> {
        if sha256(source) != *pinned {
            return Err(CompileError::Digest);
        }
        check(
            source,
            &Declared {
                world,
                kind: Kind::Javascript,
                caps: crate::limits::StaticCaps::default(),
            },
        )?;
        let Ok(text) = std::str::from_utf8(source) else {
            return Err(refused(Code::ComponentInvalid, "a JavaScript bundle is UTF-8"));
        };
        let engine = self.js_engine().await?;
        let fuel = limits.fuel.clamp(caps::FUEL_MIN, caps::COMPILE_FUEL);
        let call_limits = Limits {
            fuel,
            memory_bytes: caps::SLOT_MEMORY_BYTES,
            deadline: Duration::from_millis(caps::DEADLINE_MS),
            host_calls: caps::HOST_CALLS,
            input_bytes: source.len(),
            output_bytes: usize::try_from(limits.bytecode_bytes.min(caps::BYTECODE_BYTES)).unwrap_or(usize::MAX),
            reads: 0,
            read_records: 1,
            log_lines: 0,
            log_bytes: 0,
        };
        let within = || {
            refused(
                Code::ComponentInvalid,
                "the bundle does not compile within the compile limits",
            )
        };
        let permit = self.shares.acquire(&share, fuel).await.map_err(|_| within())?;
        let sandbox = Arc::clone(self);
        let running = Arc::clone(&engine);
        let source_text = text.to_owned();
        let task = self.guests().spawn(async move {
            let logs: SharedLogs = Arc::new(Mutex::new(Logs::new(&call_limits)));
            let mut store = store(&sandbox, call_limits, Duration::ZERO, Box::new(NoReads), &permit, logs);
            let result: wasmtime::Result<Result<RawCompiled, RawJsError>> = async {
                store.set_fuel(fuel)?;
                let instance = running.pre.instantiate_async(&mut store).await?;
                let func = instance
                    .get_typed_func::<(&str,), (Result<RawCompiled, RawJsError>,)>(&mut store, &running.compile)?;
                let (compiled,) = func.call_async(&mut store, (source_text.as_str(),)).await?;
                Ok(compiled)
            }
            .await;
            let left = store.get_fuel().unwrap_or(0);
            let outcome = result.map_err(|error| classify(&error, store.data()).0);
            // The slot is free only once the store is gone.
            drop(store);
            sandbox.shares.refund(&share, left);
            drop(permit);
            outcome
        });
        let compiled = match task.await {
            Ok(Ok(Ok(compiled))) => compiled,
            Ok(Ok(Err(RawJsError::Syntax(text) | RawJsError::Exception(text) | RawJsError::InvalidResult(text)))) => {
                return Err(refused(Code::ComponentInvalid, detail_text(&text)));
            }
            Ok(Err(_)) | Err(_) => return Err(within()),
        };
        if compiled.bytecode.len() as u64 > limits.bytecode_bytes.min(caps::BYTECODE_BYTES) {
            return Err(within());
        }
        if !compiled.exports.iter().any(|name| EXPORTS.contains(&name.as_str())) {
            return Err(refused(
                Code::WorldMismatch,
                "the bundle exports none of beforeSave, beforeDelete and validate",
            ));
        }
        let bytes = compiled.bytecode.len();
        Ok(Arc::new(Compiled {
            pre: engine.pre.clone(),
            before_save: engine.before_save,
            before_delete: engine.before_delete,
            validate: engine.validate,
            bytecode: Some(Arc::new(compiled.bytecode)),
            digest: *pinned,
            // The engine's image is shared by every bundle: a bundle's own cost is its bytecode.
            bytes: bytes.max(1) + engine.bytes / 1024,
        }))
    }
}

#[cfg(test)]
mod tests;
