//! The kernel metamodel and the metadata package format (spec p1/03).
//!
//! - [`spec`]: collection and field definitions, the package format's collection document.
//! - [`kernel`]: the six collections declared in Rust.
//! - [`package`]: the package format and the core package embedded in the binary.
//! - [`platform`]: platform resources, declared by the slice that owns each platform table.
//! - [`registry`]: the kernel and a package resolved against the `field-types` catalog and
//!   checked; `serve` and `migrate` build it without the database (C1).
//! - [`schema`]: the JSON Schemas kn-protocol publishes, generated from these types.
//! - [`canonical`]: canonical JSON and the content hash (R28).

pub mod canonical;
pub mod kernel;
pub mod package;
pub mod platform;
pub mod registry;
pub mod schema;
pub mod spec;

#[cfg(test)]
mod testing;
#[cfg(test)]
mod tests;

pub use package::{Manifest, Package, PackageDocument, PlatformFile, RecordFile};
pub use platform::PlatformResource;
pub use registry::{Collection, Field, Origin, Pattern, SystemCollectionRegistry};
pub use spec::{CollectionSpec, FieldSpec, Kind, OwnerScope, OwnerSpec, ReferenceSpec, Tenancy};
