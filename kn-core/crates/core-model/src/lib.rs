//! The kernel metamodel and the metadata package format (spec p1/03).
//!
//! - [`spec`]: collection and field definitions, the package format's collection document.
//! - [`kernel`]: the six collections declared in Rust.
//! - [`package`]: the package format and the core package embedded in the binary.
//! - [`platform`]: platform resources, declared by the slice that owns each platform table.
//! - [`registry`]: the kernel and a package resolved against the `field-types` catalog and
//!   checked; `serve` and `migrate` build it without the database (C1).
//! - [`schema`]: the JSON Schemas kn-protocol publishes, generated from these types.
//! - [`canonical`]: canonical JSON (compact and pretty) and the content hash (R28).
//! - [`protocol`]: the kn-protocol schemas kn-core embeds (spec p2/08).
//! - [`ui_routes`]: the shell's route rows and setup categories, and their package checks
//!   (spec p1/11).

pub mod canonical;
pub mod components;
pub mod kernel;
pub mod package;
pub mod platform;
pub mod protocol;
pub mod registry;
pub mod schema;
pub mod spec;
pub mod ui_routes;

#[cfg(test)]
mod testing;
#[cfg(test)]
mod tests;

pub use package::{Apply, Manifest, Package, PackageDocument, PlatformFile, RecordFile};
pub use platform::{PlatformLookup, PlatformResource};
pub use registry::{
    AuthorizationVersion, Collection, Field, Origin, Pattern, SystemCollectionRegistry, ToMany, UniqueKey, to_many_of,
};
pub use spec::{
    CollectionSpec, FieldSpec, FormulaReturnType, FormulaSpec, Kind, OnDelete, OwnerScope, OwnerSpec, ReferenceSpec,
    SchemaFromSpec, SidecarSpec, Tenancy, Within,
};

/// Picklist configuration and validation (p2/15).
pub mod picklists;
