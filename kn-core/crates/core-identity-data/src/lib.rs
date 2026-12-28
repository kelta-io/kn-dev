//! Users (spec p1/06 → Users contract, `/api/me` contract, Internal tenancy API).
//!
//! - [`users`]: the `users` write rules every write path runs (hooks bound in kn-core's wiring):
//!   login names normalized and unique (R12, R13, C13, C14), `ANONYMIZED` refused (R18), `SERVICE`
//!   rows left to their module (R21), no delete (C12), and `kn.inval.principal.<userId>` on a
//!   change the principal depends on (C16).
//! - [`me`]: the `/api/me/identity` and `/api/me/permissions` documents of a resolved principal
//!   (R22–R25).
//! - [`pats`]: personal access tokens (spec p2/01): the generator, the mint and revoke rules, the
//!   edge's lookup and last-use stamps, and the stage that revokes a deactivated user's tokens.
//! - [`signin`]: the sign-in reads and the login recording kn-identity calls through the
//!   internal API (R19, R20, C14, C20).

pub mod assignments;
pub mod browser_enrollment;
pub mod connected_apps;
pub mod me;
pub mod pats;
pub mod security;
pub mod signin;
pub mod users;

/// The `users` collection (kernel).
pub const USERS: &str = core_model::kernel::USERS;
