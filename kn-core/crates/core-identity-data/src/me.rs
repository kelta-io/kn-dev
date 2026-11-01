//! The `/api/me` documents (spec p1/06 → `/api/me` contract, R22–R25, R28) built from a principal
//! already resolved for the request. Resolving it (by the verified assertion's `sub`, in the
//! request's `TenantTx`) is core-authz's (rule 10); these functions only shape what it read.
//! Shapes: kn-protocol `schemas/core/me-identity.v1.schema.json` and
//! `me-permissions.v1.schema.json` (external contract).

use std::collections::BTreeMap;

use kn_db::TenantId;
use serde_json::{Map, Value, json};
use uuid::Uuid;

/// The permission only the platform-admin grant carries; never a profile row (C10).
pub const MANAGE_TENANTS: &str = "MANAGE_TENANTS";

/// The signed-in caller as core sees it (spec p1/06 → Terms, principal).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Principal {
    /// The user's tenant.
    pub tenant_id: TenantId,
    /// The user.
    pub user_id: Uuid,
    /// The user's email (stored lower-cased).
    pub email: String,
    /// `INTERNAL` or `PORTAL` (`SERVICE` after Phase 4).
    pub user_type: String,
    /// The user's status.
    pub status: String,
    /// When `status` last changed, on the database's clock (spec p1/09b X17).
    pub status_changed_at: jiff::Timestamp,
    /// The profile, if any.
    pub profile_id: Option<Uuid>,
    /// The profile's name, if any.
    pub profile_name: Option<String>,
    /// First and last name, or the email when both are blank ([`display_name`]).
    pub display_name: String,
    /// The profile's system permissions, granted or not; never [`MANAGE_TENANTS`].
    pub system_permissions: BTreeMap<String, bool>,
    /// Whether the user holds an effective platform-admin grant.
    pub platform_admin: bool,
}

impl Principal {
    /// Whether the profile grants `permission` ([`MANAGE_TENANTS`] is the grant's).
    pub fn has(&self, permission: &str) -> bool {
        if permission == MANAGE_TENANTS {
            return self.platform_admin;
        }
        self.system_permissions.get(permission).copied().unwrap_or(false)
    }

    /// The names the profile grants, without [`MANAGE_TENANTS`].
    pub fn granted(&self) -> impl Iterator<Item = &str> {
        self.system_permissions
            .iter()
            .filter(|(name, granted)| **granted && name.as_str() != MANAGE_TENANTS)
            .map(|(name, _)| name.as_str())
    }
}

/// `firstName` and `lastName` joined by one space and trimmed, or `email` when both are blank
/// (kn-protocol `user-lookup.v1`).
pub fn display_name(first: Option<&str>, last: Option<&str>, email: &str) -> String {
    let joined = format!("{} {}", first.unwrap_or("").trim(), last.unwrap_or("").trim());
    let joined = joined.trim();
    if joined.is_empty() {
        email.to_owned()
    } else {
        joined.to_owned()
    }
}

/// `GET /api/me/identity` (R22): exactly `userId`, `email`, `profileId`.
pub fn identity(principal: &Principal) -> Value {
    json!({
        "userId": principal.user_id,
        "email": principal.email,
        "profileId": principal.profile_id,
    })
}

/// `GET /api/me/permissions` (R23–R25, R28): every row of the profile, `true` or `false`, and
/// `MANAGE_TENANTS` from the grant; with no profile, only `MANAGE_TENANTS` and only when held.
/// Phase 1 has no object or field grants, so those maps are empty (C17).
pub fn permissions(principal: &Principal) -> Value {
    let mut system: Map<String, Value> = principal
        .system_permissions
        .iter()
        .filter(|(name, _)| name.as_str() != MANAGE_TENANTS)
        .map(|(name, granted)| (name.clone(), Value::Bool(*granted)))
        .collect();
    if principal.profile_id.is_some() || principal.platform_admin {
        system.insert(MANAGE_TENANTS.to_owned(), Value::Bool(principal.platform_admin));
    }
    json!({
        "systemPermissions": system,
        "objectPermissions": {},
        "fieldPermissions": {},
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn principal(profile: bool, rows: &[(&str, bool)], platform_admin: bool) -> Principal {
        Principal {
            tenant_id: TenantId::generate(),
            user_id: Uuid::now_v7(),
            email: "a@example.com".into(),
            user_type: "INTERNAL".into(),
            status: "ACTIVE".into(),
            status_changed_at: jiff::Timestamp::UNIX_EPOCH,
            profile_id: profile.then(Uuid::now_v7),
            profile_name: profile.then(|| "Standard User".into()),
            display_name: "a@example.com".into(),
            system_permissions: rows.iter().map(|(n, g)| ((*n).to_owned(), *g)).collect(),
            platform_admin,
        }
    }

    /// R24: no profile gives empty maps; the grant still shows.
    #[test]
    fn no_profile_gives_empty_maps() {
        let p = permissions(&principal(false, &[], false));
        assert_eq!(
            p,
            json!({"systemPermissions": {}, "objectPermissions": {}, "fieldPermissions": {}})
        );
        let p = permissions(&principal(false, &[], true));
        assert_eq!(p["systemPermissions"], json!({"MANAGE_TENANTS": true}));
    }

    /// R25, R28, C10: every row, false ones included; MANAGE_TENANTS only from the grant.
    #[test]
    fn rows_and_the_grant() {
        let member = principal(
            true,
            &[("API_ACCESS", true), ("MANAGE_USERS", false), ("MANAGE_TENANTS", true)],
            false,
        );
        assert_eq!(
            permissions(&member)["systemPermissions"],
            json!({"API_ACCESS": true, "MANAGE_USERS": false, "MANAGE_TENANTS": false})
        );
        assert!(!member.has(MANAGE_TENANTS), "a profile row never confers the grant");
        assert_eq!(member.granted().collect::<Vec<_>>(), ["API_ACCESS"]);
        let admin = principal(true, &[("API_ACCESS", true)], true);
        assert_eq!(permissions(&admin)["systemPermissions"]["MANAGE_TENANTS"], json!(true));
        assert!(admin.has(MANAGE_TENANTS));
    }

    /// R22: exactly three keys.
    #[test]
    fn identity_has_three_keys() {
        let p = principal(false, &[], false);
        let doc = identity(&p);
        assert_eq!(doc.as_object().unwrap().len(), 3);
        assert_eq!(doc["profileId"], Value::Null);
        assert_eq!(doc["userId"], json!(p.user_id.to_string()));
    }

    #[test]
    fn display_name_falls_back_to_the_email() {
        assert_eq!(display_name(Some(" Ada "), Some("Lovelace"), "a@x.io"), "Ada Lovelace");
        assert_eq!(display_name(Some(""), None, "a@x.io"), "a@x.io");
        assert_eq!(display_name(None, Some("Lovelace"), "a@x.io"), "Lovelace");
    }
}
