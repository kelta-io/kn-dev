//! Who may read and write a setting (spec p1/04 → Read and write API contract, C5). The caller
//! comes from the [`Principal`] slice p1/06 supplies through [`crate::api::PrincipalSource`]; the
//! platform-admin grant is only ever its `platform_admin` flag, never a tenant profile's
//! permission (Q2, Q16, Q23).

use std::collections::BTreeSet;

use kn_db::TenantScope;
use kn_settings::{Definition, Exposure, Scope};
use uuid::Uuid;

/// The permission `/api/admin/settings` reads need.
pub const VIEW_SETUP: &str = "VIEW_SETUP";

/// A signed-in caller, as slice p1/06 resolves it.
#[derive(Clone, Debug)]
pub struct Principal {
    /// The caller's tenant (every tenant write and read binds it; R4).
    pub tenant: TenantScope,
    /// The caller.
    pub user_id: Uuid,
    /// The caller's profile: its setting values apply to the caller's `/api/me` reads.
    pub profile_id: Option<Uuid>,
    /// The caller's system permissions in that tenant.
    pub permissions: BTreeSet<String>,
    /// The platform-admin grant (slice p1/06 decides who holds it).
    pub platform_admin: bool,
    /// A portal user: never reaches `/api/admin/**` (R13).
    pub portal: bool,
    /// The org node the request is bound to when it is below the root (kn-dev spec p9/08 R10):
    /// its path is read per request for every settings read core makes for the caller. `None`
    /// for a root binding or an unbound request.
    pub org_node: Option<Uuid>,
}

impl Principal {
    /// Whether the caller holds `permission`.
    pub fn has(&self, permission: &str) -> bool {
        self.permissions.contains(permission)
    }
}

/// Where a write lands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    /// The caller's tenant.
    Tenant,
    /// A profile of the caller's tenant.
    Profile,
    /// An org node of the caller's tenant (kn-dev spec p9/08 R6: the tenant value's permission).
    OrgNode,
    /// A tier.
    Tier,
    /// The platform.
    Platform,
}

/// The detail of a refused write check 4.
pub const FORBIDDEN_DETAIL: &str = "You do not have permission for this setting";

/// Whether `principal` may write `definition` at `level` (write check 4).
pub fn may_write(principal: &Principal, definition: &Definition, level: Level) -> bool {
    permits(|name| principal.has(name), principal.platform_admin, definition, level)
}

/// Write check 4 from its facts: `holds` answers for the caller's permissions (core-authz's
/// `setting-access` hook runs it on every path, spec p2/31 R49). Tenant and profile values need the
/// definition's `writePermission`, plus the platform-admin grant when it is `protected`; tier and
/// platform values need the grant.
pub fn permits(holds: impl Fn(&str) -> bool, platform_admin: bool, definition: &Definition, level: Level) -> bool {
    match level {
        Level::Tenant | Level::Profile | Level::OrgNode => {
            holds(&definition.write_permission) && (!definition.protected || platform_admin)
        }
        Level::Tier | Level::Platform => platform_admin,
    }
}

/// Whether `/api/admin/settings` shows `definition` to `principal` (it already holds
/// `VIEW_SETUP`): `platform` exposure only to platform admins; anyone else gets `404`.
pub fn admin_sees(principal: &Principal, definition: &Definition) -> bool {
    sees(principal.platform_admin, definition)
}

/// Write check 2 from its fact: `platform` exposure only to platform admins.
pub fn sees(platform_admin: bool, definition: &Definition) -> bool {
    definition.exposure != Exposure::Platform || platform_admin
}

/// Whether `/api/me/settings` shows `definition`: `client` exposure only.
pub fn me_sees(definition: &Definition) -> bool {
    definition.exposure == Exposure::Client
}

/// Whether a user may store their own value of `definition` (spec p1/04 write check 2).
pub fn me_writes(definition: &Definition) -> bool {
    me_sees(definition) && definition.user_editable && definition.allows(Scope::User)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use kn_db::{SchemaName, TenantId};
    use kn_settings::DEFAULT_WRITE_PERMISSION;
    use serde_json::json;

    use super::*;

    fn principal(permissions: &[&str], platform_admin: bool) -> Principal {
        Principal {
            tenant: TenantScope::new(TenantId::generate(), SchemaName::parse("t_test").unwrap()),
            user_id: Uuid::now_v7(),
            profile_id: None,
            permissions: permissions.iter().map(|p| (*p).to_owned()).collect(),
            platform_admin,
            portal: false,
            org_node: None,
        }
    }

    fn definition(protected: bool, write_permission: &str) -> Definition {
        Definition {
            key: "query.page-size.default".into(),
            label: "x".into(),
            description: String::new(),
            category: "query".into(),
            schema: json!({"type": "integer"}),
            default: json!(20),
            allowed_scopes: vec![Scope::Platform, Scope::Tier, Scope::Tenant],
            exposure: Exposure::Client,
            write_permission: write_permission.into(),
            user_editable: false,
            guard: false,
            protected,
            local: false,
            combine: None,
            owner: "core".into(),
        }
    }

    /// C5: the permission matrix. The grant comes only from the principal's flag: a tenant
    /// permission named like a platform role grants nothing.
    #[test]
    fn write_permission_matrix() {
        let member = principal(&[VIEW_SETUP], false);
        let admin = principal(&[VIEW_SETUP, DEFAULT_WRITE_PERMISSION], false);
        let pretender = principal(
            &[VIEW_SETUP, DEFAULT_WRITE_PERMISSION, "PLATFORM_ADMIN", "MANAGE_TENANTS"],
            false,
        );
        let platform = principal(&[], true);
        let platform_with_perm = principal(&[DEFAULT_WRITE_PERMISSION], true);
        let plain = definition(false, DEFAULT_WRITE_PERMISSION);
        let protected = definition(true, DEFAULT_WRITE_PERMISSION);
        let custom = definition(false, "MANAGE_USERS");

        let cases = [
            (&member, &plain, Level::Tenant, false),
            (&admin, &plain, Level::Tenant, true),
            (&admin, &custom, Level::Tenant, false),
            (&admin, &protected, Level::Tenant, false),
            (&pretender, &protected, Level::Tenant, false),
            (&pretender, &plain, Level::Tier, false),
            (&pretender, &plain, Level::Platform, false),
            (&platform, &plain, Level::Tenant, false),
            (&platform_with_perm, &protected, Level::Tenant, true),
            (&platform, &plain, Level::Tier, true),
            (&platform, &plain, Level::Platform, true),
            (&admin, &plain, Level::Tier, false),
            (&admin, &plain, Level::Platform, false),
        ];
        for (i, (who, what, level, expected)) in cases.into_iter().enumerate() {
            assert_eq!(may_write(who, what, level), expected, "case {i}");
        }
    }

    #[test]
    fn exposure() {
        let mut d = definition(false, DEFAULT_WRITE_PERMISSION);
        assert!(me_sees(&d));
        d.exposure = Exposure::Admin;
        assert!(!me_sees(&d));
        assert!(admin_sees(&principal(&[VIEW_SETUP], false), &d));
        d.exposure = Exposure::Platform;
        assert!(!admin_sees(&principal(&[VIEW_SETUP], false), &d));
        assert!(admin_sees(&principal(&[], true), &d));
    }
}
