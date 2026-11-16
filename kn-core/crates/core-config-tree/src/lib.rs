//! The portable config tree (spec p2/20): one tenant's configuration as a set of UTF-8 files.
//!
//! This crate is the shared file format, with no database and no HTTP. kn-core builds a tree
//! with [`build`]; `kn config export` and any later reader check one with [`verify`], which also
//! hydrates every item back to its logical form.
//!
//! - [`path`]: the reversible item, overlay and sidecar paths.
//! - [`digest`]: the file-set digest and the sidecar name hash, each a framed SHA-256.
//! - [`tree`]: [`build`], base items, overlays, sidecars and the manifest.
//! - [`verify`]: the strict inventory, plan and hydrate checks.
//!
//! Errors name a rule, never a key, path or value: a refusal must not disclose configuration.

pub mod digest;
pub mod path;
pub mod tree;
pub mod verify;

pub use tree::{
    Annotation, AnnotationKind, Closure, FORMAT_VERSION, FileRecord, ItemInput, ItemRef, Limits, MANIFEST_PATH,
    Manifest, ManifestItem, ResolvedSource, Selection, SidecarInput, Tree, TreeFile, TypeSchema, build,
    effective_schema_hash,
};
pub use verify::{Hydrated, Verified, verify};

/// Why a tree cannot be built or accepted.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum TreeError {
    /// A path breaks the format's grammar or bounds.
    #[error("path is not representable: {0}")]
    Path(&'static str),
    /// A configured export limit was reached; the name is the setting's.
    #[error("limit reached: {0}")]
    Limit(&'static str),
    /// A file set breaks a format rule.
    #[error("invalid tree: {0}")]
    Invalid(&'static str),
}
