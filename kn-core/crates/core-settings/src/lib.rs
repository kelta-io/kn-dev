//! Core's settings service (spec p1/04): definition checks and value validation, the layer
//! source over core's own tables, the write paths, the hooks bound in `kn_core::wiring`, the
//! settings API and the internal layers endpoint. Resolution and caching are `kn-settings`
//! (kn-sdk-rust), shared with kn-edge and kn-identity.

pub mod api;
pub mod authz;
pub mod definitions;
pub mod hooks;
pub mod internal;
pub mod layers;
pub mod node_admin;
pub mod node_guards;
pub mod nodes;
pub mod oidc_clients;
mod own;
pub mod public_media;
pub mod quota;
pub mod resources;
/// The JSON Schema subset (spec p1/04), shared with the field-type catalog (spec p2/05 D16).
pub use core_catalogs::json_schema as schema;
mod seed;
pub mod service;
pub mod tenant_settings;
pub mod tiers;
pub mod timeouts;
pub mod value;

#[cfg(test)]
mod tier;

pub use api::{ApiState, PrincipalSource};
pub use authz::Principal;
pub use layers::{DbLayers, TenantScopes, TenantTable};
pub use service::{SettingsFailure, SettingsService, Target};
pub use timeouts::SettingsTimeouts;

#[cfg(test)]
mod tests {
    /// Spec p2/23 C3: nothing configures a user cache; each `/api/me` read loads its own values.
    /// The route-table snapshot shows no `/internal/settings/users/{userId}`.
    #[test]
    fn no_user_cache() {
        let seeded = include_str!("../../../metadata/system/platform/setting-definitions.json");
        assert!(!seeded.contains("settings.cache.max-users"));
    }
}
