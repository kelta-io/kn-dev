//! User tables (spec p1/07 → Storage contract): the tables that hold the records of the
//! collections a tenant defines, in the tenant's data schema.
//!
//! - [`naming`]: the column of a field (C6) and the bounded object names.
//! - [`definition`]: the user collection definitions as storage reads them, and the definition
//!   version (storage contract, item 10).
//! - [`plan`]: the DDL operations of a definition change (DDL engine contract), pure.
//! - [`engine`]: applies them through `kn-db`'s DDL session, with the error mapping.
//! - [`reconcile`]: the `kn migrate` step `reconcile-collection-tables` (Reconcile contract).
//! - [`registry`]: every tenant's user collections, changed only by a config delivery (Q17).
//!
//! DDL runs only through [`engine::apply`] (one DDL session per change, on the writing pod) and
//! the reconcile step; nothing else here writes the data schema.

pub mod codec_columns;
pub mod definition;
pub mod engine;
pub mod naming;
pub mod plan;
pub mod reconcile;
pub mod registry;
pub mod search;

pub use definition::{UserCollection, UserField};
pub use engine::StorageError;
pub use plan::{ColumnPlan, PlanError};
pub use registry::{TenantSource, UserCollections};
