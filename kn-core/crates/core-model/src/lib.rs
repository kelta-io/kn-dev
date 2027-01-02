//! The kernel metamodel and the metadata package format (spec p1/03).
//!
//! - [`spec`]: collection and field definitions, the package format's collection document.
//! - [`kernel`]: the six collections declared in Rust.
//! - [`labels`]: a system field's display name in words (kn-dev spec p8/43).
//! - [`package`]: the package format and the core package embedded in the binary.
//! - [`platform`]: platform resources, declared by the slice that owns each platform table.
//! - [`registry`]: the kernel and a package resolved against the `field-types` catalog and
//!   checked; `serve` and `migrate` build it without the database (C1).
//! - [`schema`]: the JSON Schemas kn-protocol publishes, generated from these types.
//! - [`canonical`]: canonical JSON (compact and pretty) and the content hash (R28).
//! - [`protocol`]: the kn-protocol schemas kn-core embeds (spec p2/08).
//! - [`ui_routes`]: the shell's route rows and setup categories, and their package checks
//!   (spec p1/11).

pub mod activity_sources;
pub mod canonical;
pub mod components;
pub mod kernel;
pub mod labels;
pub mod ledger;
pub mod prefixes;
pub use prefixes::{IdProblem, Prefixes};
pub mod module_bindings;
pub mod package;
pub mod platform;
pub mod protocol;
pub mod registry;
pub mod schema;
pub mod search;
mod sharing;
pub mod spec;
pub mod tree;
pub mod ui_routes;

#[cfg(test)]
mod testing;
#[cfg(test)]
mod tests;

pub use ledger::Ledger;
pub use module_bindings::{BindingKind, BindingSpec, ModuleBinding};
pub use package::{Apply, Manifest, Package, PackageDocument, PlatformFile, RecordFile};
pub use platform::{PlatformLookup, PlatformResource};
pub use registry::{
    AuthorizationVersion, ChildRollup, Collection, CollectionIdentity, Field, HostSlot, Lifecycle, LifecycleState,
    Need, Origin, Pattern, RangeKey, RangeKind, RuleEvent, RuleSeverity, SealOperations, SealRule,
    SystemCollectionRegistry, ToMany, Transition, UniqueKey, ValidationRule, to_many_of,
};
pub use sharing::{SHARE_ACCESS_EDIT, Sharing};
pub use tree::{RangeItem, Tree, TreeReads, TreeScope, UniqueItem, UniqueScope};

/// The name of the `validation-rules` collection (spec p2/26).
pub const VALIDATION_RULES: &str = "validation-rules";
/// The name of the `lifecycles` collection (kn-dev spec p10/01).
pub const LIFECYCLES: &str = "lifecycles";
/// The name of the `record-transitions` collection (kn-dev spec p10/01 R25).
pub const RECORD_TRANSITIONS: &str = "record-transitions";
/// The name of the `seal-rules` collection (kn-dev spec p2/47).
pub const SEAL_RULES: &str = "seal-rules";
pub use spec::{
    Access, AccessWhen, AgentAccess, AgentReason, AgentWrite, AutoNumberScope, AutoNumberSpec, Classification,
    CollectionSpec, DeriveLookup, DeriveSpec, ErasureAction, FieldSpec, FlowAccess, FormulaReturnType, FormulaSpec,
    Kind, ModuleWrite, MoneyCurrency, MoneySpec, NativeWrite, OnDelete, OwnerScope, OwnerSpec, PackageRows,
    ReferenceSpec, RollupCondition, RollupFunction, RollupSpec, SchemaFromSpec, SharingSpec, SidecarSpec,
    SystemTreeScope, Tenancy, Within, WritableBy,
};

/// Picklist configuration and validation (p2/15).
pub mod picklists;
