//! Who calls core and what they may do (spec p1/06; a security path, rule 10: human review).
//!
//! - [`caller`]: the `Kn-Assertion` check, the URL's tenant and the principal of a request
//!   (Caller identity contract, C22, C24), and core's `PrincipalSource` for the settings API.
//! - [`principal`]: the principal read by user id in the user's `TenantTx`, and the grant read.
//! - [`grant`]: the platform-admin grant: grant, revoke, list, `LAST_PLATFORM_ADMIN` (C10).
//! - [`users`]: the `users` permission and grant-holder stages (R15, C19, C23).
//! - [`api`]: `/api/me/**`, `/api/admin/tenants/**`, `/api/admin/platform-admins/**`, and the
//!   collection definition routes of [`collections`].
//! - [`collections`]: `_define` and the schema read (spec p1/07), behind the caller check and,
//!   for `_define`, the `collections` write permission.
//! - [`internal`]: `/internal/tenants/**`, `/internal/principals/**`, `/internal/users/**`.

pub mod api;
pub mod caller;
pub mod collections;
pub mod error;
pub mod grant;
pub mod internal;
pub mod principal;
pub mod users;

pub use api::{AuthzParts, AuthzState};
pub use caller::{Authenticator, Caller};
pub use error::ApiError;
pub use grant::{BootstrapGrant, Grants, LAST_PLATFORM_ADMIN, grant_platform_admin};
pub use internal::InternalState;
