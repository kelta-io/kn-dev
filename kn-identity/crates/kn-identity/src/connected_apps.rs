//! Connected apps (kn-dev spec p5/08): a tenant's own OAuth clients, configured in core as the
//! `connected-apps` config type and served by kn-identity at that tenant's issuer.
//!
//! - [`registry`] (C9, C10): every tenant's apps, read from core's `GET /internal/connected-apps`,
//!   changed only in the `connected-apps` `ConfigChanged` handler (rule 3), and the reconcile that
//!   follows every load: the revoke procedure for each grant an app no longer allows.
//! - [`secret`] (C5, C8): the client secrets, stored as their HMAC (or a migrated bcrypt hash),
//!   and their check at the token and revocation endpoints.
//! - [`routes`] (C6, C7, C20, C21): `I/connected-app-secrets` and `I/connected-app-grants`, the
//!   JSON:API routes an admin uses in a browser session.
//! - [`token`] (C11, C12): the `client_credentials` grant and its machine token.
//! - [`audit`] (C22): the `connected-app.*` audit events and their coalescing windows.

pub mod audit;
pub mod registry;
pub mod routes;
pub mod secret;
pub mod token;

pub use registry::ConnectedApps;

/// Every connected app's `client_id` starts with this (kn-dev spec p5/08 C2); `identity.clients`
/// may not use it.
pub const CLIENT_PREFIX: &str = "kca_";

/// The config collection core reports app changes on (C4).
pub const CONFIG: &str = "connected-apps";

/// The permission the secrets and grants routes need (C6, C20).
pub const MANAGE: &str = "MANAGE_CONNECTED_APPS";

/// The grant type of a machine token (C11, C19).
pub const CLIENT_CREDENTIALS: &str = "client_credentials";

/// Whether `client_id` names a connected app (its prefix; C2).
pub fn is_app_client(client_id: &str) -> bool {
    client_id
        .get(..CLIENT_PREFIX.len())
        .is_some_and(|p| p.eq_ignore_ascii_case(CLIENT_PREFIX))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_clients_have_the_prefix() {
        assert!(is_app_client("kca_0123456789abcdefghjkmnpqrs"));
        assert!(!is_app_client("kelta-platform"));
        assert!(!is_app_client("kn-module-host"));
        assert!(!is_app_client("kca"));
    }
}
