//! Copied from spike (a) (`spikes/a-tenant-tx`) and extended for spike (j) with [`queue`]
//! (the shared SKIP LOCKED mechanism), `update_increment` and `platform_scan`.
//!
//! Spike (a): tenant isolation by type over Postgres row-level security, plus dynamic
//! collection SQL.
//!
//! The one rule this crate exists to make impossible to break: **tenant data is only ever
//! touched inside a transaction that bound the tenant.**
//!
//! - [`TenantId`] cannot be empty, the nil UUID, or anything but a canonical UUID.
//! - [`TenantTx`] is obtainable only from [`begin_tenant`], which runs the transaction-scoped
//!   `set_config('app.current_tenant_id', <tenant>, true)` before the value is returned.
//! - [`PlatformTx`] is obtainable only from [`begin_platform`], which binds the empty setting
//!   (the reference's `admin_bypass` key) explicitly, inside the transaction.
//! - [`Db`] never hands out its pool or a raw connection, so there is no third, unbound path.
//! - Tenant repository functions ([`insert`], [`query`]) take `&mut TenantTx` and nothing else;
//!   platform functions ([`create_collection`], [`platform_query`]) take `&mut PlatformTx`.
//!
//! The compile-time half of that proof lives in `tests/ui/` (trybuild).

mod collection;
mod error;
mod ident;
mod query;
pub mod queue;
mod tenant;
mod tx;

pub use collection::{
    BypassPolicy, CollectionDef, FieldDef, FieldType, create_collection, drop_collection,
};
pub use error::{DbError, Result};
pub use ident::{Ident, PG_IDENT_MAX_LEN, to_snake_case};
pub use query::{
    Filter, FilterOp, Page, Pagination, QueryRequest, Record, Sort, Value, insert, platform_query,
    platform_scan, query, update_increment,
};
pub use tenant::TenantId;
pub use tx::{
    Binding, Db, DbOptions, GUC_PLATFORM_SCOPE, GUC_TENANT, PlatformTx, TenantTx, begin_platform,
    begin_tenant,
};
