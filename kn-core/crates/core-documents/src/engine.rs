//! The renderer (spec p6/12 C17): kn's guest `documents-render`
//! (`kn-core/crates/documents-render`), built by `kn-core/scripts/build-renderer.sh` and vendored
//! at `engine/kn-render.wasm`, pinned by its `sha256`.
//!
//! kn-core checks the vendored bytes against the pinned digest at startup and refuses to start on
//! a mismatch. CI's `Guards` job checks the pinned digest equals the one
//! `crates/documents-render` commits, and its `Wasm renderer` job rebuilds the renderer from that
//! source twice and compares, so a swapped binary cannot pass review as a binary diff.
//!
//! **Checked at startup, compiled once ready** (spec p6/12 → Build notes, B1): [`startup_check`]
//! proves the digest, the component's shape against the pool's maxima and that it imports nothing,
//! without compiling; a serial compile takes about 30 s, so [`Renderers::warm`] compiles once, in
//! the background, single flight. Until it ends, [`Renderers::ready`] answers `None` and a render
//! is `503 DOCUMENT_RENDER_BUSY`.

use std::sync::Arc;

use core_wasm::{Renderer, Sandbox};

use crate::sha256_hex;

/// The vendored renderer component.
pub const RENDERER: &[u8] = include_bytes!("../engine/kn-render.wasm");
/// Its pinned `sha256`, lower-case hex.
pub const RENDERER_SHA256: &str = include_str!("../engine/kn-render.wasm.sha256");
/// The renderer's version: `documents-render`'s crate version, stored on each document with its
/// digest (C7, C17).
pub const RENDERER_VERSION: &str = "1.0.0";

/// Why the vendored renderer cannot run.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("the vendored kn-render.wasm is {actual}, not its pinned {pinned}")]
pub struct DigestMismatch {
    /// The digest of the vendored bytes.
    pub actual: String,
    /// The pinned digest.
    pub pinned: String,
}

/// The pinned digest.
#[must_use]
pub fn renderer_sha256() -> &'static str {
    RENDERER_SHA256.trim()
}

/// Checks `bytes` against `pinned`.
///
/// # Errors
///
/// [`DigestMismatch`] when they differ: kn-core refuses to start.
pub fn check(bytes: &[u8], pinned: &str) -> Result<(), DigestMismatch> {
    let actual = sha256_hex(bytes);
    if actual == pinned.trim() {
        Ok(())
    } else {
        Err(DigestMismatch {
            actual,
            pinned: pinned.trim().to_owned(),
        })
    }
}

/// Checks the vendored renderer.
///
/// # Errors
///
/// [`DigestMismatch`] when the vendored bytes are not the pinned ones.
pub fn check_renderer() -> Result<(), DigestMismatch> {
    check(RENDERER, RENDERER_SHA256)
}

/// What [`startup_check`] refuses.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum StartupError {
    /// The vendored bytes are not the pinned ones.
    #[error(transparent)]
    Digest(#[from] DigestMismatch),
    /// The component is past the pool's maxima, invalid, or imports something.
    #[error("the vendored renderer cannot run: {0}")]
    Shape(String),
}

/// Checks the vendored renderer before kn-core reports ready, without compiling it: its digest,
/// its shape against the pool's per-component maxima and no import (C17, C18).
///
/// # Errors
///
/// [`StartupError`]: kn-core refuses to start.
pub fn startup_check() -> Result<core_wasm::render::Shape, StartupError> {
    check_renderer()?;
    core_wasm::render::check(RENDERER).map_err(|refusal| StartupError::Shape(refusal.to_string()))
}

/// The process's compiled renderer: compiled once, in the background.
pub struct Renderers {
    sandbox: Arc<Sandbox>,
    code: Arc<[u8]>,
    compiled: tokio::sync::OnceCell<Arc<Renderer>>,
}

impl std::fmt::Debug for Renderers {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Renderers")
            .field("ready", &self.compiled.initialized())
            .finish_non_exhaustive()
    }
}

impl Renderers {
    /// The vendored renderer on `sandbox`, not compiled yet.
    #[must_use]
    pub fn new(sandbox: Arc<Sandbox>) -> Arc<Self> {
        Self::with_code(sandbox, Arc::from(RENDERER))
    }

    /// Another render guest: tests.
    #[must_use]
    pub fn with_code(sandbox: Arc<Sandbox>, code: Arc<[u8]>) -> Arc<Self> {
        Arc::new(Self {
            sandbox,
            code,
            compiled: tokio::sync::OnceCell::new(),
        })
    }

    /// The compiled renderer, once [`Renderers::warm`] has ended; `None` before. A request never
    /// waits on the compile.
    #[must_use]
    pub fn ready(&self) -> Option<Arc<Renderer>> {
        self.compiled.get().cloned()
    }

    /// The sandbox the renderer runs in.
    #[must_use]
    pub fn sandbox(&self) -> &Arc<Sandbox> {
        &self.sandbox
    }

    /// Compiles the renderer, once: a second caller waits for the first's compile.
    ///
    /// # Errors
    ///
    /// The compile's text; a later call tries again.
    pub async fn warm(&self) -> Result<Arc<Renderer>, String> {
        self.compiled
            .get_or_try_init(|| self.sandbox.compile_renderer(Arc::clone(&self.code)))
            .await
            .cloned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_vendored_renderer_matches_its_digest() {
        assert_eq!(check_renderer(), Ok(()));
    }

    #[test]
    fn a_vendored_renderer_with_another_digest_refuses_to_start() {
        let mut swapped = RENDERER[..64].to_vec();
        swapped[10] ^= 1;
        let error = check(&swapped, RENDERER_SHA256).unwrap_err();
        assert_eq!(error.pinned, renderer_sha256());
        assert_ne!(error.actual, error.pinned);
    }

    #[test]
    fn the_version_is_the_guest_crate_version() {
        let manifest = include_str!("../../documents-render/Cargo.toml");
        assert!(
            manifest
                .lines()
                .any(|line| line == format!("version = \"{RENDERER_VERSION}\"")),
            "documents-render's Cargo.toml has version {RENDERER_VERSION}"
        );
    }

    /// C17, C18: the vendored renderer fits the pool's maxima and imports nothing.
    #[test]
    fn the_vendored_renderer_passes_the_startup_check() {
        let shape = startup_check().unwrap();
        assert!(shape.checked.code_bytes > 0);
    }

    fn sandbox() -> Arc<Sandbox> {
        Sandbox::start(&core_wasm::Bootstrap {
            pool_slots: 1,
            threads: 1,
            ..core_wasm::Bootstrap::default()
        })
        .unwrap()
    }

    /// Build notes B1: a render before the compile ends finds no renderer (`503
    /// DOCUMENT_RENDER_BUSY`), and the compile is single flight.
    #[tokio::test]
    async fn a_render_before_the_compile_is_busy() {
        let renderers = Renderers::new(sandbox());
        assert!(renderers.ready().is_none());
        // A guest that is no component fails the warm-up, and a later warm-up tries again.
        let broken = Renderers::with_code(sandbox(), Arc::from(&b"\0asm"[..]));
        assert!(broken.warm().await.is_err());
        assert!(broken.ready().is_none());
    }

    /// C17: the vendored renderer compiles in kn-core's engine, links through the empty linker and
    /// renders a letter. A serial compile takes about 30 s: one test does it.
    #[tokio::test(flavor = "multi_thread")]
    async fn the_vendored_renderer_compiles_and_renders() {
        let renderers = Renderers::new(sandbox());
        let (first, second) = tokio::join!(renderers.warm(), renderers.warm());
        let renderer = first.unwrap();
        assert!(Arc::ptr_eq(&renderer, &second.unwrap()), "the compile is single flight");
        assert!(Arc::ptr_eq(&renderer, &renderers.ready().unwrap()));
        assert_eq!(
            renderer.digest().iter().map(|b| format!("{b:02x}")).collect::<String>(),
            renderer_sha256()
        );
        let template = r#"{"key":"letter","label":"Letter","collection":"contacts","body":[{"type":"heading","level":1,"content":[{"type":"text","text":"Hallo "},{"type":"field","path":"name"}]}]}"#;
        let values = r##"{"root":{"type":"record","fields":{"name":{"type":"text","value":"#panic()"}}}}"##;
        let request = core_wasm::render::Request {
            template: template.to_owned(),
            values: values.to_owned(),
            fonts: crate::fonts::family("noto-sans")
                .map(|font| core_wasm::render::Font {
                    family: font.family.to_owned(),
                    data: font.data.to_vec(),
                })
                .collect(),
            assets: Vec::new(),
            locale: "en-US".to_owned(),
            time_zone: "UTC".to_owned(),
            now: "2026-11-24T10:00:00+00:00".to_owned(),
            output: core_wasm::render::OutputKind::Pdf(core_wasm::render::PdfOptions {
                viewer_pages: 1,
                dpi: 72,
            }),
        };
        let report = renderers
            .sandbox()
            .render(
                &renderer,
                core_wasm::RenderCall {
                    kind: core_wasm::RenderKind::Generate,
                    request,
                    limits: core_wasm::RenderLimits::effective(&core_wasm::RenderSettings::default()),
                    share: core_wasm::RenderShare {
                        tenant: uuid::Uuid::from_u128(1),
                        max_concurrent: 1,
                        slot_wait_ms: 1000,
                    },
                },
            )
            .await;
        let output = report.outcome.unwrap();
        assert!(output.pdf.unwrap().starts_with(b"%PDF-"));
        assert_eq!(output.page_count, 1);
        assert_eq!(output.pages.len(), 1);
    }

    #[test]
    fn the_pinned_digest_is_the_one_the_source_commits() {
        assert_eq!(
            renderer_sha256(),
            include_str!("../../documents-render/kn-render.wasm.sha256").trim()
        );
    }
}
