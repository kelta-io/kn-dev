//! The `/api/me` documents (spec p1/06 → `/api/me` contract, R22–R25, R28) built from a principal
//! already resolved for the request. Resolving it (by the verified assertion's `sub`, in the
//! request's `TenantTx`) is core-authz's (rule 10); these functions only shape what it read.
//! Shapes: kn-protocol `schemas/core/me-identity.v1.schema.json` and
//! `me-permissions.v1.schema.json` (external contract).

use std::collections::{BTreeMap, BTreeSet};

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
    /// The user's email (stored lower-cased); none on a `SERVICE` row (kn-dev spec p4/02 C14).
    pub email: Option<String>,
    /// `INTERNAL`, `PORTAL` or `SERVICE` (a module install's service principal).
    pub user_type: String,
    /// The user's status.
    pub status: String,
    /// When `status` last changed, on the database's clock (spec p1/09b X17).
    pub status_changed_at: jiff::Timestamp,
    /// When a `SERVICE` user's install was uninstalled; it never becomes `ACTIVE` again (kn-dev
    /// spec p4/02 C16).
    pub retired_at: Option<jiff::Timestamp>,
    /// `emailVerifiedAt` (kn-dev spec p5/03 C9): when the current email was verified. Set, it is
    /// userinfo's `email_verified`. It grants nothing and is not part of the subject generation.
    pub email_verified_at: Option<jiff::Timestamp>,
    /// The profile, if any.
    pub profile_id: Option<Uuid>,
    /// The profile's name, if any.
    pub profile_name: Option<String>,
    /// First and last name, or the email when both are blank ([`display_name`]).
    pub display_name: String,
    /// The profile's system permissions (each held: a grant is its row, spec p2/04 C2); never
    /// [`MANAGE_TENANTS`].
    pub system_permissions: BTreeMap<String, bool>,
    /// Whether the user holds an effective platform-admin grant.
    pub platform_admin: bool,
    /// The install a delegated request acts through (kn-dev spec p5/01 C11): set only by
    /// core-authz's admission of a verified `amr` `delegated` assertion, never from a body. When
    /// set, `system_permissions` already holds only the intersection of both sides and
    /// `platform_admin` is `false`; every object and field decision also asks the delegation
    /// profile.
    pub delegation: Option<Delegation>,
    /// A delegated request's read-only system permissions (kn-dev spec p8/06 R3, R4): the
    /// delegation profile's `readOnlySystem`, filtered by the catalog's `delegationReadable`, met
    /// with the caller's own grants. Empty on every other request. [`Principal::has`] passes one
    /// only when [`Principal::read_intent`] is set; [`Principal::has_write`] never does, and
    /// [`Principal::granted`] never lists one.
    pub read_only_system: BTreeSet<String>,
    /// Whether the request is a read (kn-dev spec p8/06 R4): a `GET` or `HEAD`, or a `POST` on
    /// core-authz's `delegated::COMPUTE_ONLY` list. Set by core-authz's admission only.
    pub read_intent: bool,
    /// How the credential was verified (the assertion's `amr`: `oidc`, `pat`, `app`, `service` or
    /// `delegated`; kn-dev spec p10/19 R1): set by core-authz's admission only, so the audit actor's
    /// kind follows the verified credential. `None` for work no credential drives.
    pub credential: Option<&'static str>,
    /// The assignment the request is bound to (kn-dev spec p9/02 R26), whose profile
    /// `profile_id` names; `None` for an unbound read or a user without the named assignment.
    pub assignment: Option<crate::assignments::Assignment>,
    /// The staff user an impersonation token acts through (kn-dev spec p10/14 R41, R48): set by
    /// core-authz's admission only, from a verified `act` and `ro` of an `amr` `impersonation`
    /// assertion; `None` on every other request. The principal is the target's own.
    pub staff: Option<Staff>,
}

/// The staff side of an impersonation (kn-dev spec p10/14 R48): who acts, and whether the
/// token may only read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Staff {
    /// The staff user: the assertion's `act`.
    pub actor: Uuid,
    /// The assertion's `ro`.
    pub read_only: bool,
}

/// The second side of a delegated request (kn-dev spec p5/01 C6, C11): the install's service
/// principal (the verified `act` claim) and its delegation profile, read server-side.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Delegation {
    /// The install's service principal: who the caller acts through.
    pub principal_id: Uuid,
    /// The install's delegation profile: a grant set only, held by no user.
    pub profile_id: Uuid,
}

impl Principal {
    /// The service principal a delegated request acts through; `None` on every other request.
    pub fn via(&self) -> Option<Uuid> {
        self.delegation.map(|delegation| delegation.principal_id)
    }

    /// Whether the profile grants `permission` ([`MANAGE_TENANTS`] is the grant's). For a
    /// delegated read (kn-dev spec p8/06 R4) a read-only grant passes too.
    pub fn has(&self, permission: &str) -> bool {
        self.has_write(permission) || (self.read_intent && self.read_only_system.contains(permission))
    }

    /// Whether the profile grants `permission` for a write: the full grants only, never a
    /// read-only one (kn-dev spec p8/06 R4). A write-permission check calls this one.
    pub fn has_write(&self, permission: &str) -> bool {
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

/// `GET /api/me/permissions`' three maps (spec p1/06 R23–R25, R28; spec p2/04 C3, C4):
/// `systemPermissions` has every `grantable` catalog entry, `true` when the profile holds it,
/// and `MANAGE_TENANTS` from the grant; `objects` and `fields` are the access model's report
/// (core-authz `access`). With no profile: only `MANAGE_TENANTS`, and only when held.
pub fn permissions(
    principal: &Principal,
    grantable: &[&str],
    objects: Map<String, Value>,
    fields: Map<String, Value>,
) -> Value {
    if principal.profile_id.is_none() {
        let mut system = Map::new();
        if principal.platform_admin {
            system.insert(MANAGE_TENANTS.to_owned(), Value::Bool(true));
        }
        return json!({
            "systemPermissions": system,
            "objectPermissions": {},
            "fieldPermissions": {},
        });
    }
    let mut system: Map<String, Value> = grantable
        .iter()
        .filter(|name| **name != MANAGE_TENANTS)
        .map(|name| ((*name).to_owned(), Value::Bool(principal.has_write(name))))
        .collect();
    system.insert(MANAGE_TENANTS.to_owned(), Value::Bool(principal.platform_admin));
    let mut document = json!({
        "systemPermissions": system,
        "objectPermissions": objects,
        "fieldPermissions": fields,
    });
    // Kn-dev spec p8/06 R3: a delegated caller's read-only grants, apart from the full ones.
    if principal.delegation.is_some() {
        let read_only: Map<String, Value> = grantable
            .iter()
            .filter(|name| principal.read_only_system.contains(**name))
            .map(|name| ((*name).to_owned(), Value::Bool(true)))
            .collect();
        document["readOnlySystemPermissions"] = Value::Object(read_only);
    }
    document
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn principal(profile: bool, rows: &[(&str, bool)], platform_admin: bool) -> Principal {
        Principal {
            tenant_id: TenantId::generate(),
            user_id: Uuid::now_v7(),
            email: Some("a@example.com".into()),
            user_type: "INTERNAL".into(),
            status: "ACTIVE".into(),
            status_changed_at: jiff::Timestamp::UNIX_EPOCH,
            retired_at: None,
            email_verified_at: None,
            profile_id: profile.then(Uuid::now_v7),
            profile_name: profile.then(|| "Standard User".into()),
            display_name: "a@example.com".into(),
            system_permissions: rows.iter().map(|(n, g)| ((*n).to_owned(), *g)).collect(),
            platform_admin,
            delegation: None,
            read_only_system: BTreeSet::new(),
            read_intent: false,
            staff: None,
            credential: None,
            assignment: None,
        }
    }

    /// R24: no profile gives empty maps; the grant still shows.
    #[test]
    fn no_profile_gives_empty_maps() {
        let objects: Map<String, Value> = [("users".to_owned(), json!({}))].into_iter().collect();
        let p = permissions(
            &principal(false, &[], false),
            &["API_ACCESS"],
            objects.clone(),
            Map::new(),
        );
        assert_eq!(
            p,
            json!({"systemPermissions": {}, "objectPermissions": {}, "fieldPermissions": {}})
        );
        let p = permissions(&principal(false, &[], true), &["API_ACCESS"], objects, Map::new());
        assert_eq!(p["systemPermissions"], json!({"MANAGE_TENANTS": true}));
    }

    /// Spec p2/04 C4, R12; spec p1/06 C10: every grantable entry, held or not; MANAGE_TENANTS
    /// only from the grant; a held name outside the catalog is not reported.
    #[test]
    fn every_grantable_entry_and_the_grant() {
        let member = principal(
            true,
            &[("API_ACCESS", true), ("RETIRED", true), ("MANAGE_TENANTS", true)],
            false,
        );
        let grantable = ["API_ACCESS", "MANAGE_USERS"];
        assert_eq!(
            permissions(&member, &grantable, Map::new(), Map::new())["systemPermissions"],
            json!({"API_ACCESS": true, "MANAGE_USERS": false, "MANAGE_TENANTS": false})
        );
        assert!(!member.has(MANAGE_TENANTS), "a profile row never confers the grant");
        let admin = principal(true, &[("API_ACCESS", true)], true);
        assert_eq!(
            permissions(&admin, &grantable, Map::new(), Map::new())["systemPermissions"]["MANAGE_TENANTS"],
            json!(true)
        );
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
