//! Compiling (spec p4/11 → Compilation): the digest, the check, then Cranelift, once per process
//! and digest. Compiled code is never persisted or shared: no `serialize`, no `deserialize`.

use std::sync::Arc;

use sha2::{Digest as _, Sha256};
use wasmtime::component::{Component, ComponentExportIndex, InstancePre};

use crate::check::{Declared, Refusal, check};
use crate::engine::Sandbox;
use crate::state::State;

/// A SHA-256.
pub type Digest = [u8; 32];

/// The SHA-256 of `bytes`.
#[must_use]
pub fn sha256(bytes: &[u8]) -> Digest {
    Sha256::digest(bytes).into()
}

/// Why code did not compile.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum CompileError {
    /// The stored bytes are not the pinned ones. They are never run.
    #[error("the code's bytes do not match its pinned sha256")]
    Digest,
    /// The check refused it.
    #[error(transparent)]
    Refused(#[from] Refusal),
    /// The engine refused it. The text is the engine's, for the operator's log.
    #[error("the engine refused the code: {0}")]
    Engine(String),
}

/// Code ready to run: compiled, linked once, shared by every tenant that runs its digest.
pub struct Compiled {
    pub(crate) pre: InstancePre<State>,
    pub(crate) before_save: ComponentExportIndex,
    pub(crate) before_delete: ComponentExportIndex,
    pub(crate) validate: ComponentExportIndex,
    /// A JavaScript bundle's bytecode: the code then runs on the engine, whose instance and
    /// exports the fields above are. `None` for a component.
    pub(crate) bytecode: Option<Arc<Vec<u8>>>,
    pub(crate) digest: Digest,
    pub(crate) bytes: usize,
}

impl std::fmt::Debug for Compiled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Compiled")
            .field("bytes", &self.bytes)
            .finish_non_exhaustive()
    }
}

impl Compiled {
    /// The code's SHA-256.
    #[must_use]
    pub fn digest(&self) -> &Digest {
        &self.digest
    }

    /// The compiled image's size: what the compiled cache counts.
    #[must_use]
    pub fn bytes(&self) -> usize {
        self.bytes
    }
}

/// A calculator ready to run (kn-dev spec p10/06 R3): compiled and linked once per digest.
pub struct Calculator {
    pub(crate) pre: InstancePre<State>,
    pub(crate) calculate: ComponentExportIndex,
    pub(crate) digest: Digest,
    pub(crate) bytes: usize,
}

impl std::fmt::Debug for Calculator {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Calculator")
            .field("bytes", &self.bytes)
            .finish_non_exhaustive()
    }
}

impl Calculator {
    /// The component's SHA-256: the run's engine digest (kn-dev spec p10/06 R14).
    #[must_use]
    pub fn digest(&self) -> &Digest {
        &self.digest
    }

    /// The compiled image's size.
    #[must_use]
    pub fn bytes(&self) -> usize {
        self.bytes
    }
}

fn export(component: &Component, interface: &str, function: &str) -> Result<ComponentExportIndex, CompileError> {
    let name = format!("kn:extension/{interface}@1.0.0");
    let missing = || CompileError::Engine(format!("no export {interface}.{function}"));
    let instance = component.get_export_index(None, &name).ok_or_else(missing)?;
    component
        .get_export_index(Some(&instance), function)
        .ok_or_else(missing)
}

impl Sandbox {
    /// Cranelift and the linker, once: the only place a component is compiled.
    fn link(&self, code: &[u8]) -> Result<(Component, InstancePre<State>, usize), CompileError> {
        let engine = |error: wasmtime::Error| CompileError::Engine(format!("{error:#}"));
        let component = Component::new(self.engine(), code).map_err(engine)?;
        let image = component.image_range();
        let bytes = (image.end as usize).saturating_sub(image.start as usize);
        let pre = self.linker().instantiate_pre(&component).map_err(engine)?;
        Ok((component, pre, bytes))
    }

    /// Compiles a calculator on the calling thread: its digest, the check of the world
    /// `kn:extension/calculation@1.0.0`, then Cranelift. Call it on the compile pool
    /// ([`Sandbox::on_compile_pool`]).
    ///
    /// # Errors
    ///
    /// [`CompileError`].
    pub fn compile_calculator(
        &self,
        code: &[u8],
        pinned: &Digest,
        caps: crate::limits::StaticCaps,
    ) -> Result<Arc<Calculator>, CompileError> {
        if sha256(code) != *pinned {
            return Err(CompileError::Digest);
        }
        let declared = Declared {
            world: crate::check::CALCULATION_WORLD,
            kind: crate::check::Kind::Component,
            caps,
        };
        check(code, &declared)?;
        let (component, pre, bytes) = self.link(code)?;
        Ok(Arc::new(Calculator {
            calculate: export(&component, "calculator", "calculate")?,
            pre,
            digest: *pinned,
            bytes,
        }))
    }

    /// Compiles `code` on the calling thread: its digest, the check with its static caps, then
    /// Cranelift on one thread. Call it on the compile pool ([`Sandbox::compile_pooled`]).
    ///
    /// # Errors
    ///
    /// [`CompileError`].
    pub fn compile(
        &self,
        code: &[u8],
        pinned: &Digest,
        declared: &Declared<'_>,
    ) -> Result<Arc<Compiled>, CompileError> {
        if sha256(code) != *pinned {
            return Err(CompileError::Digest);
        }
        check(code, declared)?;
        let (component, pre, bytes) = self.link(code)?;
        Ok(Arc::new(Compiled {
            before_save: export(&component, "hooks", "before-save")?,
            before_delete: export(&component, "hooks", "before-delete")?,
            validate: export(&component, "validators", "validate")?,
            bytecode: None,
            pre,
            digest: *pinned,
            bytes,
        }))
    }
}
