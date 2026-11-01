//! The platform resource of tenancy (spec p1/06 → Tables, finding 15): `platform-admins`, the
//! platform table `platform_admin`. Only the platform-admin grant API writes it, so no package
//! file may carry it. Declaring it names its platform events (`kn.config.platform-admins.changed`)
//! and lets a hook or a `ConfigChanged` handler bind to it (spec p1/03 C21).

use core_model::{FieldSpec, Package, PlatformResource, ReferenceSpec};
use serde_json::{Map, Value};

/// The resource name.
pub const PLATFORM_ADMINS: &str = "platform-admins";

fn lookup(name: &str, collection: &str, column: &str) -> FieldSpec {
    FieldSpec {
        column: Some(column.to_owned()),
        reference: Some(ReferenceSpec {
            collection: collection.to_owned(),
            relationship_name: None,
        }),
        ..FieldSpec::new(name, "LOOKUP")
    }
}

/// `platform-admins`, for `kn_core::wiring::platform_resources`.
pub fn platform_resources() -> Vec<PlatformResource> {
    vec![PlatformResource {
        name: PLATFORM_ADMINS.into(),
        table: "platform_admin".into(),
        natural_key: vec!["granteeTenantId".into(), "granteeUserId".into()],
        fields: vec![
            lookup("granteeTenantId", core_model::kernel::TENANTS, "grantee_tenant_id"),
            lookup("granteeUserId", core_model::kernel::USERS, "grantee_user_id"),
            // `created_by`: audit names are implicit on collections, so the field is named for the act.
            lookup("grantedBy", core_model::kernel::USERS, "created_by"),
            FieldSpec::new("revokedAt", "DATETIME"),
            lookup("revokedBy", core_model::kernel::USERS, "revoked_by"),
        ],
        check: Some(refuse_files),
        owner_field: None,
    }]
}

/// Grants are platform data written only by the grant API (C10), never by a package.
fn refuse_files(_package: &Package, records: &[Map<String, Value>]) -> Vec<String> {
    if records.is_empty() {
        Vec::new()
    } else {
        vec![format!(
            "{PLATFORM_ADMINS} is written only through /api/admin/platform-admins, never by a package"
        )]
    }
}
