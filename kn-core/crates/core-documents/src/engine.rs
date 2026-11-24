//! The renderer (spec p6/12 C17): kn's guest `documents-render`
//! (`kn-core/crates/documents-render`), built by `kn-core/scripts/build-renderer.sh` and vendored
//! at `engine/kn-render.wasm`, pinned by its `sha256`.
//!
//! kn-core checks the vendored bytes against the pinned digest at startup and refuses to start on
//! a mismatch. CI's `Guards` job checks the pinned digest equals the one
//! `crates/documents-render` commits, and its `Wasm guests` job rebuilds the renderer from that
//! source twice and compares, so a swapped binary cannot pass review as a binary diff.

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

    #[test]
    fn the_pinned_digest_is_the_one_the_source_commits() {
        assert_eq!(
            renderer_sha256(),
            include_str!("../../documents-render/kn-render.wasm.sha256").trim()
        );
    }
}
