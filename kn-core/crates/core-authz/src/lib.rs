//! Who calls core and what they may do (spec p1/06; a security path, rule 10: human review).
//!
//! - [`access`]: the access model (spec p2/04): who may do which record action on which
//!   collection, and each field's visibility, from the profile's grants and the catalog; what
//!   `/api/me/permissions` reports.
//! - [`profiles`]: the `profiles` and grant hooks (spec p2/04): built-in profiles are fixed, a
//!   grant names a grantable catalog entry once, a profile its users hold is not deleted, grants
//!   go with their profile, collection or field.
//! - [`caller`]: the `Kn-Assertion` check, the URL's tenant and the principal of a request
//!   (Caller identity contract, C22, C24), and core's `PrincipalSource` for the settings API.
//! - [`principal`]: the principal read by user id in the user's `TenantTx`, and the grant read.
//! - [`delegated`]: the two-sided decision of a delegated request (kn-dev spec p5/01 C11).
//! - [`agent_tier`]: the plan-tier routes and collections (kn-dev spec p8/06 R1, R8).
//! - [`grant`]: the platform-admin grant: grant, revoke, list, `LAST_PLATFORM_ADMIN` (C10).
//! - [`users`]: the `users` grant-holder stage (C23).
//! - [`read_scope`]: the read scope (spec p2/03 → Access contract), the only maker of a
//!   `core_query::ReadScope`: the list, the get, each include level and the aggregate read
//!   through it.
//! - [`records`]: the record routes' gate and the permission hook of every collection (spec
//!   p1/08 C34, Q9): `readPermission` / `writePermission` are data.
//! - [`api`]: `/api/me/**`, `/api/admin/tenants/**`, `/api/admin/platform-admins/**`, and the
//!   collection definition routes of [`collections`].
//! - [`collections`]: `_define` and the schema read (spec p1/07), behind the caller check and,
//!   for `_define`, the `collections` collection's `writePermission`.
//! - [`pats`]: the personal access token API (spec p2/01): `/api/me/tokens/**` and
//!   `/api/admin/users/{userId}/tokens/**`, JSON:API through kn-jsonapi.
//! - [`views`]: the view runtime's admission (spec p2/29): the render and validation routes, the
//!   `ui-views` writer's proof and the `ui-views` validator hook.
//! - [`internal`]: `/internal/tenants/**`, `/internal/principals/**`, `/internal/users/**`,
//!   `/internal/pats/**`.

pub mod access;
pub mod agent_tier;
pub mod agent_views;
pub mod api;
pub mod approvals;
pub mod audit;
pub mod audit_log;
pub mod author;
pub mod caller;
pub mod collections;
pub mod compiler;
pub mod config_api;
pub mod config_audit;
pub mod config_export;
pub mod config_plan;
pub mod config_reset;
pub mod defined_read;
pub mod delegated;
pub mod error;
pub mod field_access;
pub mod flow_launch;
pub mod grant;
pub mod hooks;
pub mod identity_copy;
pub mod internal;
pub mod list_views;
pub mod loader;
pub mod lookup_reads;
pub mod menu_counts;
pub mod metrics;
pub mod node_admin;
pub mod org_invitations;
pub mod package_apply;
pub mod pats;
pub mod personal;
pub mod portability;
pub mod principal;
pub mod profiles;
pub mod read_scope;
pub mod record_entries;
pub mod records;
pub mod routes;
pub mod run_as;
#[cfg(test)]
mod run_identity;
pub mod run_scope;
pub mod runtime;
pub mod safe_mode;
pub mod sandboxes;
pub mod service_grants;
pub mod sharing;
pub mod slots;
pub mod snapshot;
pub mod tenant_edge;
#[cfg(test)]
mod tests;
pub mod transition_scope;
pub mod tree_gate;
pub mod trigger_permission;
pub mod ui_messages;
pub mod users;
pub mod views;

pub use api::{AuthzParts, AuthzState};
pub use caller::{Authenticator, Caller};
pub use error::ApiError;
pub use grant::{BootstrapGrant, Grants, LAST_PLATFORM_ADMIN, grant_platform_admin};
pub use internal::InternalState;
pub use records::{CollectionPermission, RecordGate};

mod identity_policy;
mod identity_security;
