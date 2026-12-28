//! Tenants (spec p1/06): the tenant registry, the [`kn_db::TenantScope`] it gives every tenant
//! transaction, the lifecycle rules, provisioning and the tenant reads of the internal API.
//!
//! - [`TenantRegistry`]: every tenant row, loaded once at startup in a `PlatformTx`
//!   (`tenant-registry`) and changed only by `kn.config.tenants.>` deliveries (rule 3). It
//!   implements `core_settings::TenantScopes`, and slice p1/07 loops tenants from it.
//! - [`lifecycle`]: the status transition table (C4).
//! - [`provision`]: [`provision::Provisioner::provision`], the one `PlatformTx` that creates a
//!   tenant, its core package and its first admin (C1).
//! - [`reads`]: the tenant reads of `/internal/tenants` from the `tenant` table, never the
//!   registry (finding 3).
//! - [`sandboxes`]: a parent's sandbox rows and the typed capabilities a sandbox step takes
//!   (kn-dev spec p6/03 → Isolation).

pub mod domains;
pub mod email_domains;
pub mod lifecycle;
#[cfg(any(test, feature = "testing"))]
pub mod migration;
pub mod provision;
pub mod reads;
pub mod registry;
pub mod resources;
pub mod sandboxes;

pub use lifecycle::{IMPORT_IN_PROGRESS, InvalidTransition, check_transition, import_open};
pub use provision::{NewTenant, ProvisionError, ProvisionedTenant, Provisioner, ReservedSegments};
pub use registry::{Tenant, TenantRegistry, Tenants};
pub use resources::PLATFORM_ADMINS;

/// The `tenants` collection (kernel).
pub const TENANTS: &str = core_model::kernel::TENANTS;
