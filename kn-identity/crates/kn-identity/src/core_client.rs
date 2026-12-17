//! Calls to core (spec p1/09a → Internal calls): only spec 06's routes that name kn-identity as
//! a caller, each with `KN_INTERNAL_TOKEN` and bounded by `identity.core-call.timeout-ms`
//! (rule 8). kn-identity reads and writes no core table.

pub mod impersonation;
pub mod plans;
pub mod provisioning;
pub mod security;
pub mod sign_in;

use std::time::Duration;

use futures::future::BoxFuture;
use jiff::Timestamp;
use kn_audit::receipts::{Lookup, LookupRequest, LookupResponse};
use kn_config::{Live, Secret};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use url::Url;
use uuid::Uuid;

/// Every core route kn-identity calls, as `(method, path)`; the client calls no other.
pub const ROUTES: [(&str, &str); 25] = [
    ("GET", "/internal/tenants"),
    ("GET", "/internal/tenants/{id}"),
    ("GET", "/internal/principals/{tenantId}/{userId}"),
    ("POST", "/internal/users/lookup"),
    ("POST", "/internal/users/{userId}/logins"),
    ("POST", security::ADMISSIONS),
    ("POST", security::SUBJECTS),
    ("POST", security::AUTOMATIC_POLICY),
    ("POST", security::PASSWORD_POLICY),
    ("POST", security::CREATION_RECEIPTS),
    ("POST", AUDIT_RECEIPTS),
    ("GET", PRINCIPAL_GRANT_JWKS),
    ("GET", sign_in::SIGN_IN_DATA),
    ("GET", CONNECTED_APPS),
    ("GET", CONNECTED_APP),
    ("GET", MODULE_CALL_JWKS),
    ("POST", OIDC_CLIENT_READS),
    ("POST", provisioning::FEDERATED_USERS),
    ("POST", impersonation::IMPERSONATION_CHECKS),
    ("GET", OAUTH_RESOURCES),
    ("POST", plans::RESERVATIONS),
    ("POST", plans::OUTCOMES),
    ("POST", ASSIGNMENT_USES),
    ("GET", NODE_SUBTREE),
    ("GET", CUSTOM_HOSTS),
];

/// Kn-dev spec p9/02 R16: records an assignment's use (`lastUsedAt`), no body, `204`.
pub const ASSIGNMENT_USES: &str = "/internal/org-assignments/{tenantId}/{id}/uses";
/// Kn-dev spec p9/02 R30, C7 (kn-protocol `org-node-subtree.v1`): a node and every descendant,
/// each with its effective cutoff.
pub const NODE_SUBTREE: &str = "/internal/org-nodes/{tenantId}/{id}/subtree";
/// The cap of one [`NODE_SUBTREE`] answer: `quota.max-org-nodes` ids and cutoffs.
pub const MAX_SUBTREE_BYTES: usize = 8 << 20;

/// Kn-dev spec p9/10 R18, R19 (kn-protocol `openapi/internal/custom-hosts.yaml`): the custom-host
/// registry, one page of at most [`CUSTOM_HOSTS_PAGE_SIZE`] hosts ordered by host, or with
/// `filter[domain]` the one host a domain holds.
pub const CUSTOM_HOSTS: &str = "/internal/custom-hosts";
/// The page size kn-identity asks for (the internal contract's page size).
pub const CUSTOM_HOSTS_PAGE_SIZE: u32 = 500;
/// The cap of one page of [`CUSTOM_HOSTS`]: 500 hosts of at most 253 characters and four ids.
pub const MAX_CUSTOM_HOSTS_PAGE_BYTES: usize = 1 << 20;

/// One custom host and its holder (kn-protocol `schemas/internal/custom-host.v1`).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomHost {
    /// The host name, lower-case ASCII.
    pub host: String,
    /// The tenant that holds it.
    pub tenant_id: Uuid,
    /// The domain row that holds it.
    pub domain_id: Uuid,
    /// The host node.
    pub org_node_id: Uuid,
    /// Changes whenever the holder changes.
    pub generation: i64,
}

/// One page of [`CUSTOM_HOSTS`].
#[derive(Clone, Debug, Deserialize)]
pub struct CustomHostPage {
    /// The hosts, by host.
    pub data: Vec<CustomHost>,
    /// The next page's cursor (`page[after]`); none on the last page.
    pub next: Option<String>,
}

/// Which assignment a principal read answers for (kn-dev spec p9/02 C14).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum At {
    /// The user's root assignment (`orgAssignment=root`).
    Root,
    /// One assignment (`orgAssignment=<id>`).
    Assignment(Uuid),
}

impl At {
    /// The query value.
    pub fn query(self) -> String {
        match self {
            Self::Root => "root".to_owned(),
            Self::Assignment(id) => id.to_string(),
        }
    }
}

/// The assignment a principal read answers with `orgAssignment` (kn-protocol `principal.v1`
/// `assignment`).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AssignmentState {
    /// The assignment.
    pub id: Uuid,
    /// Its node.
    pub org_node_id: Uuid,
    /// `ACTIVE` or `SUSPENDED`.
    pub status: String,
    /// Its node, or an ancestor, is suspended (spec p9/01 R14).
    pub effectively_suspended: bool,
    /// The effective cutoff (R34): the latest of its own and of its node's and every ancestor's.
    #[serde(default)]
    pub access_cutoff_at: Option<Timestamp>,
}

/// One node of a [`NODE_SUBTREE`] answer.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SubtreeNode {
    /// The node.
    pub id: Uuid,
    /// Its effective cutoff.
    pub access_cutoff_at: Option<Timestamp>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Subtree {
    nodes: Vec<SubtreeNode>,
}

/// One live assignment of a user, as core's lookup answers it (kn-protocol `user-lookup.v1`
/// `assignments`; kn-dev spec p9/02 R12, R33).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveAssignment {
    /// The assignment.
    pub id: Uuid,
    /// Its node.
    pub org_node_id: Uuid,
    /// The node's name.
    pub org_node_name: String,
    /// The node type's `displayName`.
    pub org_node_type_display_name: String,
    /// The assignment's profile.
    pub profile_id: Uuid,
    /// Its name.
    pub profile_name: String,
    /// The last binding (R16).
    #[serde(default)]
    pub last_used_at: Option<Timestamp>,
    /// When it was made.
    pub created_at: Timestamp,
    /// (kn-dev spec p9/09 R25) The node and its ancestors, nearest first, the root last. A core
    /// older than p9/09 sends none: an empty path holds only the root (see [`Self::on_path`]).
    #[serde(default)]
    pub org_node_path: Vec<Uuid>,
    /// (kn-dev spec p9/09 R24, R25) The sign-in policy at the node, combined along its path by
    /// core. `None` (an older core) is the tenant's: no node restriction.
    #[serde(default)]
    pub sign_in_policy: Option<SignInPolicy>,
}

impl LiveAssignment {
    /// Whether `node` is this assignment's node or one of its ancestors (kn-dev spec p9/09 R18,
    /// R26 (b)). `None` is the root, an ancestor of every node.
    pub fn on_path(&self, node: Option<Uuid>) -> bool {
        node.is_none_or(|node| self.org_node_id == node || self.org_node_path.contains(&node))
    }

    /// `allowedMethods` at the node (R26 (c)): `None` allows every method.
    pub fn allowed_methods(&self) -> Option<&[String]> {
        self.sign_in_policy.as_ref().and_then(|p| p.allowed_methods.as_deref())
    }

    /// `mfaRequired` at the node (R27).
    pub fn node_mfa(&self) -> bool {
        self.sign_in_policy.as_ref().is_some_and(|p| p.mfa_required)
    }
}

/// The sign-in policy at an assignment's node (kn-protocol `user-lookup.v1` `signInPolicy`,
/// kn-dev spec p9/09 R24, R25).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SignInPolicy {
    /// `identity.sign-in.allowed-methods`: the method names that may bind here; `None`: all.
    #[serde(default)]
    pub allowed_methods: Option<Vec<String>>,
    /// `identity.mfa.required`.
    #[serde(default)]
    pub mfa_required: bool,
    /// The `identity.password.*` policy at the node (R29).
    #[serde(default)]
    pub password: Option<NodePasswordPolicy>,
}

/// The password policy at a node (kn-dev spec p9/09 R29): combined with the tenant's and every
/// other live assignment's at each password set.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NodePasswordPolicy {
    /// `identity.password.min-length`.
    pub min_length: u32,
    /// `identity.password.required-character-classes`: an unknown class fails the read (closed).
    #[serde(default)]
    pub required_character_classes: Vec<crate::password::policy::CharacterClass>,
    /// `identity.password.history-depth`.
    pub history_depth: u32,
    /// `identity.password.max-age-days`.
    pub max_age_days: u32,
    /// `identity.password.dictionary-check`.
    pub dictionary_check: bool,
    /// `identity.password.personal-data-check`.
    pub personal_data_check: bool,
}

/// Core's resource read (kn-dev spec p8/07 C11, C13, C21; kn-protocol
/// `schemas/internal/oauth-resource.v1`): `?resource=<uri>[&caller=<userId>]`.
pub const OAUTH_RESOURCES: &str = "/internal/oauth-resources/{tenantId}";
/// The cap of one [`OAUTH_RESOURCES`] answer.
pub const MAX_OAUTH_RESOURCE_BYTES: usize = 16 << 10;

/// One resource route of a tenant (kn-protocol `oauth-resource.v1`).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OauthResource {
    /// The resource URI, as core built it.
    pub resource: String,
    /// The installed module.
    pub module_id: String,
    /// The install.
    pub install_id: Uuid,
    /// The install's service principal (C21: a delegation's `act.sub`).
    pub principal_id: Uuid,
    /// The module's title, for the consent page.
    pub title: String,
    /// The route's permission.
    pub permission: String,
    /// With `caller`: whether that user holds the route's permission and `API_ACCESS`.
    pub caller_holds: Option<bool>,
}

/// The capability read of an `oidc-providers` row's client secret (kn-dev spec p5/06 → The client
/// secret): body exactly `{"tenantId", "provider"}`, at most [`MAX_OIDC_CLIENT_BYTES`] back.
pub const OIDC_CLIENT_READS: &str = "/internal/vault/capabilities/identity.oidc-client/reads";
/// The cap of one [`OIDC_CLIENT_READS`] answer.
pub const MAX_OIDC_CLIENT_BYTES: usize = 64 << 10;

/// The answer of [`OIDC_CLIENT_READS`] (spec p3/05 C14): only the secret is read, straight into a
/// [`Secret`], so the value is never a plain `String` field anything could print.
#[derive(Deserialize)]
struct OidcClientRead {
    secret: OidcClientSecret,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OidcClientSecret {
    #[serde(deserialize_with = "secret_string")]
    client_secret: Secret<String>,
}

fn secret_string<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Secret<String>, D::Error> {
    String::deserialize(deserializer).map(Secret::new)
}

/// Every routable tenant's connected apps, or one tenant's (kn-dev spec p5/08 C4, C9), one page
/// of at most [`MAX_CONNECTED_APPS_PAGE_BYTES`].
pub const CONNECTED_APPS: &str = "/internal/connected-apps";
/// One connected app and whether a caller covers its grants (C4, C6), at most
/// [`MAX_CONNECTED_APP_BYTES`].
pub const CONNECTED_APP: &str = "/internal/connected-apps/{tenantId}/{appId}";
/// The cap of one page of [`CONNECTED_APPS`].
pub const MAX_CONNECTED_APPS_PAGE_BYTES: usize = 1 << 20;
/// The cap of one [`CONNECTED_APP`] answer.
pub const MAX_CONNECTED_APP_BYTES: usize = 64 << 10;
/// The page size kn-identity asks for.
pub const CONNECTED_APPS_PAGE_SIZE: u32 = 500;

/// Core's `module-call` keys (kn-dev spec p4/07 C18): the JWKS that verifies core's calls to
/// kn-identity's native job route (kn-dev spec p5/08 C24), at most
/// [`kn_jose::jwk::MAX_JWKS_BYTES`].
pub const MODULE_CALL_JWKS: &str = "/internal/modules/module-call-jwks";

/// One connected app as core reads it for kn-identity (kn-protocol
/// `schemas/internal/connected-app.v1.schema.json`): never a secret, a verifier or `permissions`.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConnectedApp {
    /// The app's tenant.
    pub tenant_id: Uuid,
    /// The item's id.
    pub app_id: Uuid,
    /// `kca_` and 26 Crockford base32 characters.
    pub client_id: String,
    /// The natural key.
    pub name: String,
    /// The display name.
    pub display_name: Option<String>,
    /// What the app is for (kn-dev spec p5/09 C7: the consent page shows it).
    #[serde(default)]
    pub description: Option<String>,
    /// The code flow asks the user before a code (kn-dev spec p5/09 C1).
    pub require_consent: bool,
    /// `confidential` or `public`.
    #[serde(rename = "type")]
    pub client_type: crate::clients::ClientType,
    /// `authorization_code`, `refresh_token`, `client_credentials`.
    pub grant_types: Vec<String>,
    /// The registered redirect URIs.
    pub redirect_uris: Vec<String>,
    /// `openid`, `profile`, `email`, `api`.
    pub scopes: Vec<String>,
    /// The access token's lifetime.
    pub access_token_ttl_seconds: u64,
    /// Inactive apps are unknown clients.
    pub active: bool,
    /// The app's `SERVICE` principal: null until the app first had `client_credentials`.
    pub principal_id: Option<Uuid>,
    /// The item's last change.
    pub updated_at: Timestamp,
    /// Only on the one-row read with `caller`: whether the caller holds every grant of the app.
    #[serde(default)]
    pub caller_covers: Option<bool>,
    /// A portal app (kn-dev spec p5/11 → The connected app): its pages may ask for a sign-in link
    /// (`POST I/sign-in-links`).
    pub sign_in_links: bool,
    /// Its pages may create accounts (`POST I/portal-signups`); only with `sign_in_links`.
    pub self_signup: bool,
    /// The profile a self-signup user gets: the app's `signupProfile`, else `Portal User`.
    pub signup_profile_id: Uuid,
    /// That profile's name, which the sign-in method's offer check matches.
    pub signup_profile: String,
    /// The app's login initiation URI (OIDC third-party initiated login), where an invite lands.
    pub initiate_login_uri: Option<String>,
    /// The tenant builds and runs the app (kn-dev spec p10/15 R1): no consent, device sessions.
    pub first_party: bool,
    /// The app's code and refresh use a DPoP proof of one device key (R2).
    pub require_dpop: bool,
    /// The app's grant records the browser session it came from (R3).
    pub browser_session_bound: bool,
    /// The app's refresh idle limit in seconds, shortening the tenant's (R5).
    pub refresh_idle_timeout_seconds: Option<u64>,
    /// The app's refresh family age limit in seconds, shortening the tenant's (R5).
    pub refresh_max_age_seconds: Option<u64>,
}

impl ConnectedApp {
    /// Whether the app lists `grant_type`.
    pub fn allows_grant(&self, grant_type: &str) -> bool {
        self.grant_types.iter().any(|g| g == grant_type)
    }

    /// Whether the app is an active portal app: an active `authorization_code` app with
    /// `signInLinks` (kn-dev spec p5/11 → The connected app).
    pub fn is_portal(&self) -> bool {
        self.active && self.sign_in_links && self.allows_grant("authorization_code")
    }

    /// Whether the app is an active public app with the code flow: a browser app on its own
    /// origin may call the token endpoints (kn-dev spec p10/15 R8).
    pub fn is_public_code(&self) -> bool {
        self.active && self.client_type == crate::clients::ClientType::Public && self.allows_grant("authorization_code")
    }

    /// Whether the app is an active portal app that offers self-signup.
    pub fn offers_signup(&self) -> bool {
        self.is_portal() && self.self_signup
    }

    /// The display name, else the name.
    pub fn label(&self) -> &str {
        self.display_name.as_deref().unwrap_or(&self.name)
    }
}

/// One page of [`CONNECTED_APPS`].
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConnectedAppPage {
    /// The apps, by tenant id then app id.
    pub data: Vec<ConnectedApp>,
    /// The next page's cursor; none on the last page.
    pub next: Option<String>,
}

/// Core's `principal-grant` keys (kn-dev spec p4/02 C20 (4)): the JWKS of that ring's `next`,
/// `current` and `previous` keys, read with [`kn_jose::jwk::MAX_JWKS_BYTES`] as its cap.
pub const PRINCIPAL_GRANT_JWKS: &str = "/internal/modules/principal-grant-jwks";

/// The audit receipt lookup (spec p2/11 → Durable transfer).
pub const AUDIT_RECEIPTS: &str = "/internal/audit-receipts/lookup";

/// A tenant of `/internal/tenants`.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TenantDoc {
    /// The tenant id.
    pub id: Uuid,
    /// Its slug.
    pub slug: String,
    /// Tenant display name for identity page titles.
    pub name: String,
    /// `PROVISIONING`, `ACTIVE`, `SUSPENDED`, `DECOMMISSIONED`.
    pub status: String,
    /// When `status` last changed (spec 09b X17).
    pub status_changed_at: Timestamp,
    /// The parent of a sandbox (kn-dev spec p6/03), `None` for every other tenant.
    #[serde(default)]
    pub parent_tenant_id: Option<Uuid>,
    /// The parent's status as the reader last saw it: set by the registry and the tenant sweep
    /// ([`TenantDoc::with_parent`]), never read from core's document. Unset reads as a missing
    /// parent, so a sandbox fails closed.
    #[serde(skip)]
    pub parent_status: Option<String>,
}

impl TenantDoc {
    /// Whether it answers requests: kn-sdk-rust's one rule (kn-dev spec p6/03 C5), its own status
    /// `ACTIVE` and, for a sandbox, its parent's too.
    pub fn is_routable(&self) -> bool {
        let status = |text: &str| text.parse::<kn_service::TenantStatus>().ok();
        let Some(own) = status(&self.status) else {
            return false;
        };
        let parent = match (self.parent_tenant_id, self.parent_status.as_deref()) {
            (None, _) => kn_service::tenancy::Parent::None,
            (Some(_), Some(text)) => status(text).map_or(
                kn_service::tenancy::Parent::Missing,
                kn_service::tenancy::Parent::Present,
            ),
            (Some(_), None) => kn_service::tenancy::Parent::Missing,
        };
        kn_service::tenancy::routable(own, parent)
    }

    /// This document with its parent's status from `parent` (`None`: not found).
    #[must_use]
    pub fn with_parent(mut self, parent: Option<&TenantDoc>) -> Self {
        self.parent_status = parent
            .filter(|p| Some(p.id) == self.parent_tenant_id)
            .map(|p| p.status.clone());
        self
    }
}

#[derive(Deserialize)]
struct TenantList {
    tenants: Vec<TenantDoc>,
}

/// A principal of `/internal/principals/{tenantId}/{userId}`.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Principal {
    /// The user.
    pub user_id: Uuid,
    /// The user's tenant.
    pub tenant_id: Uuid,
    /// The email; `null` for a `SERVICE` principal, which has none (kn-dev spec p4/02 C14).
    #[serde(default)]
    pub email: Option<String>,
    /// `INTERNAL`, `PORTAL`, `SERVICE`.
    pub user_type: String,
    /// `ACTIVE`, …
    pub status: String,
    /// When `status` last changed.
    pub status_changed_at: Timestamp,
    /// The profile.
    #[serde(default)]
    pub profile_id: Option<Uuid>,
    /// The profile's name.
    #[serde(default)]
    pub profile_name: Option<String>,
    /// The display name.
    #[serde(default)]
    pub display_name: Option<String>,
    /// The granted system permissions.
    #[serde(default)]
    pub system_permissions: Vec<String>,
    /// The user holds the platform-admin grant.
    #[serde(default)]
    pub platform_admin: bool,
    /// `users.emailVerifiedAt` is set (kn-dev spec p5/03 C9). Absent from an older core: `false`.
    #[serde(default)]
    pub email_verified: bool,
    /// When a `SERVICE` principal was retired for good (its install was uninstalled; kn-dev spec
    /// p4/02 C16); absent for every other principal.
    #[serde(default)]
    pub retired_at: Option<Timestamp>,
    /// The install whose service principal this is: only on a `SERVICE` principal (kn-dev spec
    /// p5/01 C8 (9)).
    #[serde(default)]
    pub tenant_module_id: Option<Uuid>,
    /// The install's delegation profile: only on a `SERVICE` principal (kn-dev spec p5/01 C6).
    #[serde(default)]
    pub delegation_profile_id: Option<Uuid>,
    /// With `orgAssignment`: the assignment read (kn-dev spec p9/02 C14), `None` when it names no
    /// assignment of this user, and without the parameter.
    #[serde(default)]
    pub assignment: Option<AssignmentState>,
}

/// The user type of a module install's service principal (kn-dev spec p4/02 C14).
pub const SERVICE: &str = "SERVICE";

impl Principal {
    /// `ACTIVE` and `INTERNAL`.
    pub fn is_active_internal(&self) -> bool {
        self.status == "ACTIVE" && self.user_type == "INTERNAL"
    }

    /// `ACTIVE` and `PORTAL` (kn-dev spec p5/10: a portal user holds only sign-in links).
    pub fn is_active_portal(&self) -> bool {
        self.status == "ACTIVE" && self.user_type == crate::core_client::sign_in::PORTAL
    }

    /// `ACTIVE`, `SERVICE` and not retired: a principal the service-token grant serves (kn-dev
    /// spec p4/02 C20 (9)).
    pub fn is_active_service(&self) -> bool {
        self.status == "ACTIVE" && self.user_type == SERVICE && self.retired_at.is_none()
    }

    /// `ACTIVE`, `INTERNAL` or `PORTAL`: a caller a delegated token may act for (kn-dev spec p5/01
    /// C8 (10)).
    pub fn is_active_person(&self) -> bool {
        self.status == "ACTIVE" && (self.user_type == "INTERNAL" || self.user_type == "PORTAL")
    }

    /// Whether it holds `permission`.
    pub fn has(&self, permission: &str) -> bool {
        self.system_permissions.iter().any(|p| p == permission)
    }

    /// The login a test signs in with: the email, or `""` for a principal without one.
    #[cfg(test)]
    pub(crate) fn login(&self) -> &str {
        self.email.as_deref().unwrap_or_default()
    }

    /// The display name, or the email when there is none (`""` for neither).
    pub fn name(&self) -> &str {
        self.display_name
            .as_deref()
            .or(self.email.as_deref())
            .unwrap_or_default()
    }
}

/// A match of `POST /internal/users/lookup`: an `ACTIVE`, non-service user.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LoginMatch {
    /// The user.
    pub user_id: Uuid,
    /// The email.
    pub email: String,
    /// The profile.
    #[serde(default)]
    pub profile_id: Option<Uuid>,
    /// The profile's name.
    #[serde(default)]
    pub profile_name: Option<String>,
    /// `INTERNAL` or `PORTAL`.
    pub user_type: String,
    /// The display name.
    pub display_name: String,
    /// The first name, null when blank (userinfo's `given_name`). Absent from a core older than
    /// the claim decisions, which reads as none.
    #[serde(default)]
    pub first_name: Option<String>,
    /// The last name, null when blank (userinfo's `family_name`); as `first_name`.
    #[serde(default)]
    pub last_name: Option<String>,
    /// The user's last change (userinfo's `updated_at`); as `first_name`.
    #[serde(default)]
    pub updated_at: Option<Timestamp>,
    /// When `status` last changed.
    pub status_changed_at: Timestamp,
    /// `users.emailVerifiedAt` is set (kn-dev spec p5/03 C9): userinfo's and the ID token's
    /// `email_verified`. Absent from an older core: `false`.
    #[serde(default)]
    pub email_verified: bool,
    /// The user's live assignments (kn-dev spec p9/02 R12, R33), by `lastUsedAt` (most recent
    /// first, never used last), node name, id. `profileId` and `profileName` above are the root
    /// assignment's.
    #[serde(default)]
    pub assignments: Vec<LiveAssignment>,
}

impl LoginMatch {
    /// The profile names of the live assignments (kn-dev spec p9/02 R33): a sign-in method passes
    /// when it allows one of them.
    pub fn profile_names(&self) -> impl Iterator<Item = &str> {
        self.assignments.iter().map(|a| a.profile_name.as_str())
    }
}

/// A match of `POST /internal/users/lookup` with `anyStatus` (kn-dev spec p5/03 → The request,
/// step 4): a non-service user in any status, with that status.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StatusMatch {
    /// The match.
    #[serde(flatten)]
    pub matched: LoginMatch,
    /// `ACTIVE`, `INACTIVE`, …
    pub status: String,
}

/// Why a call failed.
#[derive(Debug, thiserror::Error)]
pub enum CoreError {
    /// `404`.
    #[error("not found")]
    NotFound,
    /// Unreachable, over the timeout, or any other answer: `503`, never a guess.
    #[error("core unavailable: {0}")]
    Unavailable(String),
}

/// The calls kn-identity makes to core. [`HttpCore`] in production; a stub in tests.
pub trait CoreApi: Send + Sync + 'static {
    /// Strict current caller admission, before target locks; missing implementations fail closed.
    fn security_admit(
        &self,
        _request: security::AdmissionRequest,
        _deadline: tokio::time::Instant,
    ) -> BoxFuture<'_, Result<security::CallerAdmission, security::Error>> {
        Box::pin(async { Err(security::Error::Unavailable) })
    }
    /// Privileged target observation; it confers no authority to issue a credential.
    fn security_subject(
        &self,
        _tenant: Uuid,
        _user: Uuid,
        _deadline: tokio::time::Instant,
    ) -> BoxFuture<'_, Result<security::SubjectObservation, security::Error>> {
        Box::pin(async { Err(security::Error::Unavailable) })
    }
    /// Authoritative automatic policy observation, never a cached/default boolean fallback.
    fn automatic_policy(
        &self,
        _tenant: Uuid,
        _origin: security::Origin,
        _deadline: tokio::time::Instant,
    ) -> BoxFuture<'_, Result<security::AutomaticPolicy, security::Error>> {
        Box::pin(async { Err(security::Error::Unavailable) })
    }
    /// Authoritative target password policy, admitted before hashing.
    fn password_policy(
        &self,
        _tenant: Uuid,
        _deadline: tokio::time::Instant,
    ) -> BoxFuture<'_, Result<security::PasswordPolicy, security::Error>> {
        Box::pin(async { Err(security::Error::Unavailable) })
    }
    /// Durable Core source receipt proving automatic creation provenance before recognition.
    fn creation_receipt(
        &self,
        _tenant: Uuid,
        _user: Uuid,
        _operation: Uuid,
        _deadline: tokio::time::Instant,
    ) -> BoxFuture<'_, Result<security::CreationReceipt, security::Error>> {
        Box::pin(async { Err(security::Error::Unavailable) })
    }
    /// Kn-dev spec p9/07 R22: core's org node invitation, a `NODE_INVITATION` trigger's receipt.
    fn node_invitation(
        &self,
        _tenant: Uuid,
        _operation: Uuid,
        _deadline: tokio::time::Instant,
    ) -> BoxFuture<'_, Result<security::CreationReceipt, security::Error>> {
        Box::pin(async { Err(security::Error::Unavailable) })
    }
    /// `GET /internal/tenants`.
    fn tenants(&self) -> BoxFuture<'_, Result<Vec<TenantDoc>, CoreError>>;
    /// `GET /internal/tenants/{id}`.
    fn tenant(&self, id: Uuid) -> BoxFuture<'_, Result<TenantDoc, CoreError>>;
    /// `GET /internal/principals/{tenantId}/{userId}`.
    fn principal(&self, tenant: Uuid, user: Uuid) -> BoxFuture<'_, Result<Principal, CoreError>>;
    /// `GET /internal/principals/{tenantId}/{userId}?orgAssignment=<id|root>` (kn-dev spec p9/02
    /// C14): the principal with the assignment's profile, permissions and state. A core without it
    /// fails closed.
    fn principal_at(&self, _tenant: Uuid, _user: Uuid, _at: At) -> BoxFuture<'_, Result<Principal, CoreError>> {
        Box::pin(async { Err(CoreError::Unavailable("no assignment-keyed principal read".to_owned())) })
    }
    /// `GET /internal/principals/{tenantId}/{userId}?via=<act.sub>&orgAssignment=<id>` (kn-dev spec
    /// p8/06 R5(a), p9/02 C14): the two-sided principal of a delegated request, the caller side
    /// the assignment's. A core without it fails closed.
    fn principal_via(
        &self,
        _tenant: Uuid,
        _user: Uuid,
        _via: Uuid,
        _assignment: Uuid,
    ) -> BoxFuture<'_, Result<plans::ViaPrincipal, CoreError>> {
        Box::pin(async { Err(CoreError::Unavailable("no via-keyed principal read".to_owned())) })
    }
    /// `POST /internal/org-assignments/{tenantId}/{id}/uses` (kn-dev spec p9/02 R16). A core
    /// without it fails.
    fn record_assignment_use(&self, _tenant: Uuid, _assignment: Uuid) -> BoxFuture<'_, Result<(), CoreError>> {
        Box::pin(async { Err(CoreError::Unavailable("no assignment uses".to_owned())) })
    }
    /// `GET /internal/org-nodes/{tenantId}/{id}/subtree` (kn-dev spec p9/02 R30). A core without it
    /// fails closed.
    fn org_node_subtree(&self, _tenant: Uuid, _node: Uuid) -> BoxFuture<'_, Result<Vec<SubtreeNode>, CoreError>> {
        Box::pin(async { Err(CoreError::Unavailable("no org-node subtree".to_owned())) })
    }
    /// `GET /internal/custom-hosts?page[after]=&page[size]=&filter[domain]=` (kn-dev spec p9/10
    /// R18, R19): one page of the custom-host registry, or the host `domain` holds. A core without
    /// it fails closed.
    fn custom_hosts<'a>(
        &'a self,
        _after: Option<&'a str>,
        _domain: Option<Uuid>,
    ) -> BoxFuture<'a, Result<CustomHostPage, CoreError>> {
        Box::pin(async { Err(CoreError::Unavailable("no custom hosts".to_owned())) })
    }
    /// `POST /internal/operation-plans/{id}/reservations` (kn-dev spec p8/06 R12). A core without
    /// it fails closed.
    fn reserve_plan<'a>(
        &'a self,
        _plan: Uuid,
        _reservation: &'a plans::Reservation,
    ) -> BoxFuture<'a, Result<plans::Reserved, CoreError>> {
        Box::pin(async { Err(CoreError::Unavailable("no operation-plan reservations".to_owned())) })
    }
    /// `POST /internal/operation-plans/{id}/outcomes` (kn-dev spec p8/06 R12).
    fn plan_outcome<'a>(
        &'a self,
        _plan: Uuid,
        _tenant: Uuid,
        _status: u16,
        _codes: &'a [String],
    ) -> BoxFuture<'a, Result<(), CoreError>> {
        Box::pin(async { Err(CoreError::Unavailable("no operation-plan outcomes".to_owned())) })
    }
    /// `POST /internal/users/lookup` `{tenantId, login}`.
    fn lookup<'a>(&'a self, tenant: Uuid, login: &'a str) -> BoxFuture<'a, Result<LoginMatch, CoreError>>;
    /// `POST /internal/users/lookup` `{tenantId, login, anyStatus: true}` (kn-dev spec p5/03): the
    /// user `login` names in any status. A core without it fails closed.
    fn lookup_any<'a>(&'a self, _tenant: Uuid, _login: &'a str) -> BoxFuture<'a, Result<StatusMatch, CoreError>> {
        Box::pin(async { Err(CoreError::Unavailable("no any-status lookup".to_owned())) })
    }
    /// `POST /internal/users/{userId}/logins` `{tenantId}`.
    fn record_login(&self, tenant: Uuid, user: Uuid) -> BoxFuture<'_, Result<(), CoreError>>;
    /// `POST /internal/audit-receipts/lookup`: which of these events core has stored, and its
    /// storage states. Read-only, on the core timeout.
    fn audit_receipts(&self, request: LookupRequest) -> BoxFuture<'_, Result<Lookup, CoreError>>;
    /// `GET /internal/modules/principal-grant-jwks` (kn-dev spec p4/02 C20 (4)): the body, at most
    /// [`kn_jose::jwk::MAX_JWKS_BYTES`], on the core timeout. A core without it fails closed.
    fn principal_grant_jwks(&self) -> BoxFuture<'_, Result<bytes::Bytes, CoreError>> {
        Box::pin(async { Err(CoreError::Unavailable("no principal-grant keys".to_owned())) })
    }
    /// `GET /internal/identity/sign-in/{tenantId}?locales=…` (kn-dev spec p5/02 C7): the tenant's
    /// methods, theme and identity copy, at most [`sign_in::MAX_SIGN_IN_DATA_BYTES`], on the core
    /// timeout. `locales` is already normalized ([`crate::pages::copy::locales`]). `query`'s
    /// `org_node`, a non-root node only, is sent as `orgNode` (kn-dev spec p9/08 R14): the theme,
    /// copy and brand name at that node; its `discovery_node` as `discoveryNode` and its
    /// `home_realm_domain` as `homeRealmDomain` (kn-dev spec p9/09 R20, R21). A core without it
    /// fails closed.
    fn sign_in_data<'a>(
        &'a self,
        _tenant: Uuid,
        _query: sign_in::Query<'a>,
        _locales: &'a [String],
    ) -> BoxFuture<'a, Result<sign_in::SignInData, sign_in::SignInDataError>> {
        Box::pin(async { Err(sign_in::SignInDataError::Unavailable("no sign-in data".to_owned())) })
    }
    /// `GET /internal/connected-apps?filter[tenant]=&page[after]=&page[size]=` (kn-dev spec p5/08
    /// C4): one page of every routable tenant's apps, or of `tenant`'s. A core without it fails
    /// closed.
    fn connected_apps<'a>(
        &'a self,
        _tenant: Option<Uuid>,
        _after: Option<&'a str>,
    ) -> BoxFuture<'a, Result<ConnectedAppPage, CoreError>> {
        Box::pin(async { Err(CoreError::Unavailable("no connected apps".to_owned())) })
    }
    /// `GET /internal/connected-apps/{tenantId}/{appId}?caller=` (C4, C6): one app, with
    /// `callerCovers` when `caller` is given. A core without it fails closed.
    fn connected_app(
        &self,
        _tenant: Uuid,
        _app: Uuid,
        _caller: Option<Uuid>,
    ) -> BoxFuture<'_, Result<ConnectedApp, CoreError>> {
        Box::pin(async { Err(CoreError::Unavailable("no connected apps".to_owned())) })
    }
    /// `GET /internal/oauth-resources/{tenantId}?resource=&caller=` (kn-dev spec p8/07 C11): the
    /// resource route `resource` names, `NotFound` when none. A core without it fails closed.
    fn oauth_resource<'a>(
        &'a self,
        _tenant: Uuid,
        _resource: &'a str,
        _caller: Option<Uuid>,
    ) -> BoxFuture<'a, Result<OauthResource, CoreError>> {
        Box::pin(async { Err(CoreError::Unavailable("no oauth resources".to_owned())) })
    }
    /// `GET /internal/modules/module-call-jwks` (kn-dev spec p4/07 C18): the body, at most
    /// [`kn_jose::jwk::MAX_JWKS_BYTES`], on the core timeout. A core without it fails closed.
    fn module_call_jwks(&self) -> BoxFuture<'_, Result<bytes::Bytes, CoreError>> {
        Box::pin(async { Err(CoreError::Unavailable("no module-call keys".to_owned())) })
    }
    /// `POST /internal/vault/capabilities/identity.oidc-client/reads` (kn-dev spec p5/06 → The
    /// client secret): the provider's client secret, read once per callback and never cached. A
    /// refusal (`422`) and an outage are both an error: the callback refuses either way. A core
    /// without it fails closed.
    fn oidc_client_secret<'a>(
        &'a self,
        _tenant: Uuid,
        _provider: &'a str,
    ) -> BoxFuture<'a, Result<Secret<String>, CoreError>> {
        Box::pin(async { Err(CoreError::Unavailable("no oidc-client capability".to_owned())) })
    }
    /// `POST /internal/tenants/{tenantId}/federated-users` (kn-dev spec p5/07): creates or
    /// reapplies a federated sign-in's user by the provider's rules, which core evaluates from its
    /// own row. A core without it fails closed.
    fn provision_federated_user<'a>(
        &'a self,
        _tenant: Uuid,
        _request: &'a provisioning::Request,
    ) -> BoxFuture<'a, Result<provisioning::Provisioned, provisioning::ProvisionError>> {
        Box::pin(async {
            Err(provisioning::ProvisionError::Unavailable(
                "no federated-users route".to_owned(),
            ))
        })
    }
    /// `POST /internal/tenants/{tenantId}/impersonation-checks` (kn-dev spec p10/14 R40): core's
    /// one decision of a staff impersonation. A core without it fails closed.
    fn impersonation_check<'a>(
        &'a self,
        _tenant: Uuid,
        _request: &'a impersonation::Check,
    ) -> BoxFuture<'a, Result<impersonation::Allowed, impersonation::CheckError>> {
        Box::pin(async {
            Err(impersonation::CheckError::Unavailable(
                "no impersonation-checks route".to_owned(),
            ))
        })
    }
}

/// Core over HTTP.
pub struct HttpCore {
    client: reqwest::Client,
    base: Url,
    token: Secret<String>,
    timeout: Live<Duration>,
}

impl std::fmt::Debug for HttpCore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HttpCore")
            .field("base", &self.base.as_str())
            .finish_non_exhaustive()
    }
}

/// The failure counter's name (Q16).
pub const FAILURES_METRIC: &str = "identity_core_call_failures_total";

impl HttpCore {
    /// A client of core at `base` (`KN_CORE_URL`), every call bounded by `timeout`.
    pub fn new(base: Url, token: Secret<String>, timeout: impl Into<Live<Duration>>) -> Result<Self, String> {
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            // The per-call timeout below is the live setting; this one is its ceiling.
            .timeout(Duration::from_secs(30))
            .build()
            .map_err(|e| e.to_string())?;
        Ok(Self {
            client,
            base,
            token,
            timeout: timeout.into(),
        })
    }

    fn url(&self, path: &str) -> Result<Url, CoreError> {
        self.base.join(path).map_err(|e| CoreError::Unavailable(e.to_string()))
    }

    async fn send(&self, request: reqwest::RequestBuilder, route: &'static str) -> Result<bytes::Bytes, CoreError> {
        self.send_capped(request, route, None).await
    }

    /// [`HttpCore::send`], refusing an answer body over `cap` bytes without reading the rest.
    async fn send_capped(
        &self,
        request: reqwest::RequestBuilder,
        route: &'static str,
        cap: Option<usize>,
    ) -> Result<bytes::Bytes, CoreError> {
        let request = request.header("authorization", format!("Bearer {}", self.token.expose()));
        let call = async {
            let mut response = request
                .send()
                .await
                .map_err(|e| CoreError::Unavailable(e.to_string()))?;
            match response.status().as_u16() {
                200..=299 => match cap {
                    None => response
                        .bytes()
                        .await
                        .map_err(|e| CoreError::Unavailable(e.to_string())),
                    Some(cap) => {
                        let mut body = bytes::BytesMut::new();
                        while let Some(chunk) = response
                            .chunk()
                            .await
                            .map_err(|e| CoreError::Unavailable(e.to_string()))?
                        {
                            if body.len() + chunk.len() > cap {
                                return Err(CoreError::Unavailable(format!("answer over {cap} bytes")));
                            }
                            body.extend_from_slice(&chunk);
                        }
                        Ok(body.freeze())
                    }
                },
                404 => Err(CoreError::NotFound),
                status => Err(CoreError::Unavailable(format!("status {status}"))),
            }
        };
        let result = match tokio::time::timeout(self.timeout.get(), call).await {
            Ok(result) => result,
            Err(_) => Err(CoreError::Unavailable("timed out".to_owned())),
        };
        if let Err(CoreError::Unavailable(error)) = &result {
            tracing::warn!(route, %error, metric = FAILURES_METRIC, "core call failed");
        }
        result
    }

    async fn get<T: DeserializeOwned>(&self, path: &str, route: &'static str) -> Result<T, CoreError> {
        let bytes = self.send(self.client.get(self.url(path)?), route).await?;
        serde_json::from_slice(&bytes).map_err(|e| CoreError::Unavailable(e.to_string()))
    }

    async fn post(&self, path: &str, body: serde_json::Value, route: &'static str) -> Result<bytes::Bytes, CoreError> {
        let request = self
            .client
            .post(self.url(path)?)
            .header("content-type", "application/json")
            .body(body.to_string());
        self.send(request, route).await
    }
}

impl CoreApi for HttpCore {
    fn creation_receipt(
        &self,
        tenant: Uuid,
        user: Uuid,
        operation: Uuid,
        deadline: tokio::time::Instant,
    ) -> BoxFuture<'_, Result<security::CreationReceipt, security::Error>> {
        Box::pin(security::creation_receipt(self, tenant, user, operation, deadline))
    }
    fn node_invitation(
        &self,
        tenant: Uuid,
        operation: Uuid,
        deadline: tokio::time::Instant,
    ) -> BoxFuture<'_, Result<security::CreationReceipt, security::Error>> {
        Box::pin(security::node_invitation(self, tenant, operation, deadline))
    }
    fn security_admit(
        &self,
        request: security::AdmissionRequest,
        deadline: tokio::time::Instant,
    ) -> BoxFuture<'_, Result<security::CallerAdmission, security::Error>> {
        Box::pin(security::admit(self, request, deadline))
    }
    fn security_subject(
        &self,
        tenant: Uuid,
        user: Uuid,
        deadline: tokio::time::Instant,
    ) -> BoxFuture<'_, Result<security::SubjectObservation, security::Error>> {
        Box::pin(security::observe(self, tenant, user, deadline))
    }
    fn automatic_policy(
        &self,
        tenant: Uuid,
        origin: security::Origin,
        deadline: tokio::time::Instant,
    ) -> BoxFuture<'_, Result<security::AutomaticPolicy, security::Error>> {
        Box::pin(security::automatic_policy(self, tenant, origin, deadline))
    }
    fn password_policy(
        &self,
        tenant: Uuid,
        deadline: tokio::time::Instant,
    ) -> BoxFuture<'_, Result<security::PasswordPolicy, security::Error>> {
        Box::pin(security::password_policy(self, tenant, deadline))
    }
    fn tenants(&self) -> BoxFuture<'_, Result<Vec<TenantDoc>, CoreError>> {
        Box::pin(async move {
            let list: TenantList = self.get("/internal/tenants", ROUTES[0].1).await?;
            Ok(list.tenants)
        })
    }

    fn tenant(&self, id: Uuid) -> BoxFuture<'_, Result<TenantDoc, CoreError>> {
        Box::pin(async move { self.get(&format!("/internal/tenants/{id}"), ROUTES[1].1).await })
    }

    fn principal(&self, tenant: Uuid, user: Uuid) -> BoxFuture<'_, Result<Principal, CoreError>> {
        Box::pin(async move {
            self.get(&format!("/internal/principals/{tenant}/{user}"), ROUTES[2].1)
                .await
        })
    }

    fn principal_at(&self, tenant: Uuid, user: Uuid, at: At) -> BoxFuture<'_, Result<Principal, CoreError>> {
        Box::pin(async move {
            let read: Principal = self
                .get(
                    &format!("/internal/principals/{tenant}/{user}?orgAssignment={}", at.query()),
                    ROUTES[2].1,
                )
                .await?;
            // The answer is the one asked for, or it is no answer.
            match (at, &read.assignment) {
                (At::Assignment(id), Some(found)) if found.id != id => {
                    Err(CoreError::Unavailable("another assignment's answer".to_owned()))
                }
                _ => Ok(read),
            }
        })
    }

    fn record_assignment_use(&self, tenant: Uuid, assignment: Uuid) -> BoxFuture<'_, Result<(), CoreError>> {
        Box::pin(async move {
            let request = self
                .client
                .post(self.url(&format!("/internal/org-assignments/{tenant}/{assignment}/uses"))?);
            self.send(request, ASSIGNMENT_USES).await.map(drop)
        })
    }

    fn custom_hosts<'a>(
        &'a self,
        after: Option<&'a str>,
        domain: Option<Uuid>,
    ) -> BoxFuture<'a, Result<CustomHostPage, CoreError>> {
        Box::pin(async move {
            let mut url = self.url(CUSTOM_HOSTS)?;
            {
                let mut query = url.query_pairs_mut();
                if let Some(after) = after {
                    query.append_pair("page[after]", after);
                }
                query.append_pair("page[size]", &CUSTOM_HOSTS_PAGE_SIZE.to_string());
                if let Some(domain) = domain {
                    query.append_pair("filter[domain]", &domain.to_string());
                }
            }
            let bytes = self
                .send_capped(self.client.get(url), CUSTOM_HOSTS, Some(MAX_CUSTOM_HOSTS_PAGE_BYTES))
                .await?;
            serde_json::from_slice(&bytes).map_err(|e| CoreError::Unavailable(e.to_string()))
        })
    }

    fn org_node_subtree(&self, tenant: Uuid, node: Uuid) -> BoxFuture<'_, Result<Vec<SubtreeNode>, CoreError>> {
        Box::pin(async move {
            let request = self
                .client
                .get(self.url(&format!("/internal/org-nodes/{tenant}/{node}/subtree"))?);
            let bytes = self.send_capped(request, NODE_SUBTREE, Some(MAX_SUBTREE_BYTES)).await?;
            let read: Subtree = serde_json::from_slice(&bytes).map_err(|e| CoreError::Unavailable(e.to_string()))?;
            Ok(read.nodes)
        })
    }

    fn principal_via(
        &self,
        tenant: Uuid,
        user: Uuid,
        via: Uuid,
        assignment: Uuid,
    ) -> BoxFuture<'_, Result<plans::ViaPrincipal, CoreError>> {
        Box::pin(async move {
            let read: plans::ViaPrincipal = self
                .get(
                    &format!("/internal/principals/{tenant}/{user}?via={via}&orgAssignment={assignment}"),
                    ROUTES[2].1,
                )
                .await?;
            // The answer is computed through the install this request names, or it is no answer.
            if read.via != via {
                return Err(CoreError::Unavailable("another install's answer".to_owned()));
            }
            Ok(read)
        })
    }

    fn reserve_plan<'a>(
        &'a self,
        plan: Uuid,
        reservation: &'a plans::Reservation,
    ) -> BoxFuture<'a, Result<plans::Reserved, CoreError>> {
        Box::pin(plans::reserve(self, plan, reservation))
    }

    fn plan_outcome<'a>(
        &'a self,
        plan: Uuid,
        tenant: Uuid,
        status: u16,
        codes: &'a [String],
    ) -> BoxFuture<'a, Result<(), CoreError>> {
        Box::pin(plans::outcome(self, plan, tenant, status, codes))
    }

    fn lookup<'a>(&'a self, tenant: Uuid, login: &'a str) -> BoxFuture<'a, Result<LoginMatch, CoreError>> {
        Box::pin(async move {
            let body = serde_json::json!({ "tenantId": tenant, "login": login });
            let bytes = self.post("/internal/users/lookup", body, ROUTES[3].1).await?;
            serde_json::from_slice(&bytes).map_err(|e| CoreError::Unavailable(e.to_string()))
        })
    }

    fn lookup_any<'a>(&'a self, tenant: Uuid, login: &'a str) -> BoxFuture<'a, Result<StatusMatch, CoreError>> {
        Box::pin(async move {
            let body = serde_json::json!({ "tenantId": tenant, "login": login, "anyStatus": true });
            let bytes = self.post("/internal/users/lookup", body, ROUTES[3].1).await?;
            serde_json::from_slice(&bytes).map_err(|e| CoreError::Unavailable(e.to_string()))
        })
    }

    fn record_login(&self, tenant: Uuid, user: Uuid) -> BoxFuture<'_, Result<(), CoreError>> {
        Box::pin(async move {
            let body = serde_json::json!({ "tenantId": tenant });
            self.post(&format!("/internal/users/{user}/logins"), body, ROUTES[4].1)
                .await
                .map(drop)
        })
    }

    fn audit_receipts(&self, request: LookupRequest) -> BoxFuture<'_, Result<Lookup, CoreError>> {
        Box::pin(async move {
            let body = serde_json::to_value(&request).map_err(|e| CoreError::Unavailable(e.to_string()))?;
            let bytes = self.post(AUDIT_RECEIPTS, body, AUDIT_RECEIPTS).await?;
            let response: LookupResponse =
                serde_json::from_slice(&bytes).map_err(|e| CoreError::Unavailable(e.to_string()))?;
            Ok(Lookup::from(response))
        })
    }

    fn principal_grant_jwks(&self) -> BoxFuture<'_, Result<bytes::Bytes, CoreError>> {
        Box::pin(async move {
            let request = self.client.get(self.url(PRINCIPAL_GRANT_JWKS)?);
            self.send_capped(request, PRINCIPAL_GRANT_JWKS, Some(kn_jose::jwk::MAX_JWKS_BYTES))
                .await
        })
    }

    fn sign_in_data<'a>(
        &'a self,
        tenant: Uuid,
        query: sign_in::Query<'a>,
        locales: &'a [String],
    ) -> BoxFuture<'a, Result<sign_in::SignInData, sign_in::SignInDataError>> {
        // Logged by the caller, once per tenant per minute (`pages::read`).
        Box::pin(sign_in::read(self, tenant, query, locales))
    }

    fn connected_apps<'a>(
        &'a self,
        tenant: Option<Uuid>,
        after: Option<&'a str>,
    ) -> BoxFuture<'a, Result<ConnectedAppPage, CoreError>> {
        Box::pin(async move {
            let mut url = self.url(CONNECTED_APPS)?;
            {
                let mut query = url.query_pairs_mut();
                if let Some(tenant) = tenant {
                    query.append_pair("filter[tenant]", &tenant.to_string());
                }
                if let Some(after) = after {
                    query.append_pair("page[after]", after);
                }
                query.append_pair("page[size]", &CONNECTED_APPS_PAGE_SIZE.to_string());
            }
            let bytes = self
                .send_capped(
                    self.client.get(url),
                    CONNECTED_APPS,
                    Some(MAX_CONNECTED_APPS_PAGE_BYTES),
                )
                .await?;
            serde_json::from_slice(&bytes).map_err(|e| CoreError::Unavailable(e.to_string()))
        })
    }

    fn connected_app(
        &self,
        tenant: Uuid,
        app: Uuid,
        caller: Option<Uuid>,
    ) -> BoxFuture<'_, Result<ConnectedApp, CoreError>> {
        Box::pin(async move {
            let mut url = self.url(&format!("{CONNECTED_APPS}/{tenant}/{app}"))?;
            if let Some(caller) = caller {
                url.query_pairs_mut().append_pair("caller", &caller.to_string());
            }
            let bytes = self
                .send_capped(self.client.get(url), CONNECTED_APP, Some(MAX_CONNECTED_APP_BYTES))
                .await?;
            let found: ConnectedApp =
                serde_json::from_slice(&bytes).map_err(|e| CoreError::Unavailable(e.to_string()))?;
            if found.tenant_id != tenant || found.app_id != app {
                return Err(CoreError::Unavailable("another app's answer".to_owned()));
            }
            Ok(found)
        })
    }

    fn oauth_resource<'a>(
        &'a self,
        tenant: Uuid,
        resource: &'a str,
        caller: Option<Uuid>,
    ) -> BoxFuture<'a, Result<OauthResource, CoreError>> {
        Box::pin(async move {
            let mut url = self.url(&format!("/internal/oauth-resources/{tenant}"))?;
            {
                let mut query = url.query_pairs_mut();
                query.append_pair("resource", resource);
                if let Some(caller) = caller {
                    query.append_pair("caller", &caller.to_string());
                }
            }
            let bytes = self
                .send_capped(self.client.get(url), OAUTH_RESOURCES, Some(MAX_OAUTH_RESOURCE_BYTES))
                .await?;
            let found: OauthResource =
                serde_json::from_slice(&bytes).map_err(|e| CoreError::Unavailable(e.to_string()))?;
            if found.resource != resource {
                return Err(CoreError::Unavailable("another resource's answer".to_owned()));
            }
            Ok(found)
        })
    }

    fn module_call_jwks(&self) -> BoxFuture<'_, Result<bytes::Bytes, CoreError>> {
        Box::pin(async move {
            let request = self.client.get(self.url(MODULE_CALL_JWKS)?);
            self.send_capped(request, MODULE_CALL_JWKS, Some(kn_jose::jwk::MAX_JWKS_BYTES))
                .await
        })
    }

    fn oidc_client_secret<'a>(
        &'a self,
        tenant: Uuid,
        provider: &'a str,
    ) -> BoxFuture<'a, Result<Secret<String>, CoreError>> {
        Box::pin(async move {
            let body = serde_json::json!({ "tenantId": tenant, "provider": provider });
            let request = self
                .client
                .post(self.url(OIDC_CLIENT_READS)?)
                .header("content-type", "application/json")
                .body(body.to_string());
            let bytes = self
                .send_capped(request, OIDC_CLIENT_READS, Some(MAX_OIDC_CLIENT_BYTES))
                .await?;
            // The error names no part of the body: it holds the secret.
            let read: OidcClientRead =
                serde_json::from_slice(&bytes).map_err(|_| CoreError::Unavailable("unreadable answer".to_owned()))?;
            Ok(read.secret.client_secret)
        })
    }
    fn provision_federated_user<'a>(
        &'a self,
        tenant: Uuid,
        request: &'a provisioning::Request,
    ) -> BoxFuture<'a, Result<provisioning::Provisioned, provisioning::ProvisionError>> {
        Box::pin(provisioning::provision(self, tenant, request))
    }
    fn impersonation_check<'a>(
        &'a self,
        tenant: Uuid,
        request: &'a impersonation::Check,
    ) -> BoxFuture<'a, Result<impersonation::Allowed, impersonation::CheckError>> {
        Box::pin(impersonation::check(self, tenant, request))
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::collections::BTreeSet;
    use std::sync::{Arc, Mutex};

    use axum::Router;
    use axum::body::Bytes as Body;
    use axum::extract::{Request, State};
    use axum::routing::any;

    use super::*;

    type Seen = Arc<Mutex<Vec<(String, String, String)>>>;

    async fn record(State(seen): State<Seen>, request: Request) -> axum::response::Response {
        let method = request.method().to_string();
        let path = request.uri().path().to_owned();
        let body = axum::body::to_bytes(request.into_body(), 1 << 16)
            .await
            .unwrap_or_default();
        seen.lock()
            .unwrap()
            .push((method, path.clone(), String::from_utf8_lossy(&body).into_owned()));
        let answer = if path == "/internal/tenants" {
            r#"{"tenants":[]}"#.to_owned()
        } else if path.ends_with("/impersonation-checks") {
            let body: serde_json::Value = serde_json::from_slice(&body).unwrap_or_default();
            format!(
                r#"{{"allow":true,"target":{{"userId":{},"userType":"INTERNAL","orgNode":"00000000-0000-7000-8000-000000000004","assignment":"00000000-0000-7000-8000-000000000005","profileId":"00000000-0000-7000-8000-000000000006","profileName":"Agent"}},"mode":"read-only"}}"#,
                body["target"]["userId"]
            )
        } else if path.starts_with("/internal/tenants/") && !path.ends_with("/federated-users") {
            r#"{"id":"00000000-0000-7000-8000-000000000001","slug":"a","name":"Tenant A","status":"ACTIVE","statusChangedAt":"2026-01-01T00:00:00Z"}"#.to_owned()
        } else if path.starts_with("/internal/principals/") {
            r#"{"userId":"00000000-0000-7000-8000-000000000002","tenantId":"00000000-0000-7000-8000-000000000001","email":"a@x.test","userType":"INTERNAL","status":"ACTIVE","statusChangedAt":"2026-01-01T00:00:00Z","systemPermissions":[],"platformAdmin":false}"#.to_owned()
        } else if path.starts_with("/internal/identity/sign-in/") {
            format!(
                r#"{{"tenantId":"{}","seeded":true,"methods":[],"theme":null,"locale":"en","messages":{{}}}}"#,
                path.rsplit('/').next().unwrap_or_default()
            )
        } else if path == PRINCIPAL_GRANT_JWKS || path == MODULE_CALL_JWKS {
            r#"{"keys":[]}"#.to_owned()
        } else if path == CONNECTED_APPS || path == CUSTOM_HOSTS {
            r#"{"data":[],"next":null}"#.to_owned()
        } else if path.starts_with("/internal/connected-apps/") {
            let mut parts = path.rsplit('/');
            let app = parts.next().unwrap_or_default().to_owned();
            let tenant = parts.next().unwrap_or_default().to_owned();
            format!(
                r#"{{"tenantId":"{tenant}","appId":"{app}","clientId":"kca_01jcx5m8q2r7t9v3w6y8z0a4bc","name":"a","displayName":null,"requireConsent":true,"type":"confidential","grantTypes":["client_credentials"],"redirectUris":[],"scopes":["api"],"accessTokenTtlSeconds":900,"active":true,"principalId":null,"updatedAt":"2026-01-01T00:00:00Z","callerCovers":true,"signInLinks":false,"selfSignup":false,"signupProfileId":"{app}","signupProfile":"Portal User","initiateLoginUri":null,"firstParty":false,"requireDpop":false,"browserSessionBound":false,"refreshIdleTimeoutSeconds":null,"refreshMaxAgeSeconds":null}}"#
            )
        } else if path == OIDC_CLIENT_READS {
            r#"{"credential":"00000000-0000-7000-8000-000000000009","credentialType":"oidc-client","properties":{"issuer":"https://idp.test","clientId":"kelta"},"secret":{"clientSecret":"s3cret-value"}}"#.to_owned()
        } else if path.ends_with("/federated-users") {
            r#"{"outcome":"created","user":{"userId":"00000000-0000-7000-8000-000000000002","email":"a@x.test","profileId":null,"profileName":null,"userType":"INTERNAL","displayName":"A","firstName":null,"lastName":null,"updatedAt":"2026-01-01T00:00:00Z","statusChangedAt":"2026-01-01T00:00:00Z","status":"PENDING_ACTIVATION"}}"#.to_owned()
        } else if path.starts_with("/internal/org-nodes/") {
            format!(
                r#"{{"nodes":[{{"id":"{}","accessCutoffAt":null}}]}}"#,
                path.split('/').nth(4).unwrap_or_default()
            )
        } else if path == "/internal/users/lookup" {
            r#"{"userId":"00000000-0000-7000-8000-000000000002","email":"a@x.test","userType":"INTERNAL","displayName":"A","statusChangedAt":"2026-01-01T00:00:00Z"}"#.to_owned()
        } else {
            return axum::response::IntoResponse::into_response(axum::http::StatusCode::NO_CONTENT);
        };
        axum::response::Response::new(axum::body::Body::from(Body::from(answer)))
    }

    async fn serve(router: Router) -> Url {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, router).await });
        Url::parse(&format!("http://{address}")).unwrap()
    }

    fn pattern_of(path: &str) -> String {
        path.split('/')
            .enumerate()
            .map(|(i, part)| {
                if Uuid::parse_str(part).is_ok() {
                    let app = path.starts_with("/internal/connected-apps/");
                    match (path.starts_with("/internal/principals/") || app, i) {
                        (false, 4) if path.starts_with("/internal/identity/sign-in/") => "{tenantId}",
                        (true, 3) => "{tenantId}",
                        (true, _) if app => "{appId}",
                        (true, _) => "{userId}",
                        (false, 3) if path.starts_with("/internal/users/") => "{userId}",
                        (false, 3) if path.ends_with("/federated-users") => "{tenantId}",
                        (false, 3) if path.ends_with("/impersonation-checks") => "{tenantId}",
                        (false, 3) if path.starts_with("/internal/oauth-resources/") => "{tenantId}",
                        (false, 3) if path.starts_with("/internal/org-") => "{tenantId}",
                        _ => "{id}",
                    }
                    .to_owned()
                } else {
                    part.to_owned()
                }
            })
            .collect::<Vec<_>>()
            .join("/")
    }

    /// C21: the client's routes are exactly the Internal calls table.
    #[tokio::test]
    async fn calls_only_spec_06_routes() {
        let seen: Seen = Arc::default();
        let url = serve(Router::new().fallback(any(record)).with_state(seen.clone())).await;
        let core = HttpCore::new(url, Secret::new("t".repeat(32)), Duration::from_secs(5)).unwrap();
        let (t, u) = (Uuid::now_v7(), Uuid::now_v7());
        core.tenants().await.unwrap();
        core.tenant(t).await.unwrap();
        core.principal(t, u).await.unwrap();
        core.principal_at(t, u, At::Root).await.unwrap();
        core.lookup(t, "a@x.test").await.unwrap();
        core.record_login(t, u).await.unwrap();
        core.record_assignment_use(t, u).await.unwrap();
        assert_eq!(core.org_node_subtree(t, t).await.unwrap().len(), 1);
        assert!(
            core.custom_hosts(Some("a.test"), Some(u))
                .await
                .unwrap()
                .data
                .is_empty()
        );
        let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
        // The stub deliberately returns no security DTO: every strict parser must refuse it,
        // while the actual client still proves each declared HTTP method/path was invoked.
        assert!(
            security::admit(&core, security::route_test_admission(), deadline)
                .await
                .is_err()
        );
        assert!(security::observe(&core, t, u, deadline).await.is_err());
        assert!(
            security::automatic_policy(&core, t, security::Origin::RuntimeUser, deadline)
                .await
                .is_err()
        );
        assert!(security::password_policy(&core, t, deadline).await.is_err());
        assert!(
            security::creation_receipt(&core, t, u, Uuid::now_v7(), deadline)
                .await
                .is_err()
        );
        let lookup = LookupRequest {
            tenant_id: t,
            source: crate::audit::PRODUCER.to_owned(),
            items: Vec::new(),
        };
        assert!(core.audit_receipts(lookup).await.is_err());
        core.principal_grant_jwks().await.unwrap();
        core.sign_in_data(t, sign_in::Query::default(), &["en".to_owned()])
            .await
            .unwrap();
        core.connected_apps(Some(t), Some("a.b")).await.unwrap();
        core.connected_app(t, u, Some(u)).await.unwrap();
        core.module_call_jwks().await.unwrap();
        let _ = core
            .oauth_resource(t, "https://kelta.example.test/acme/modules/kn-mcp", Some(u))
            .await;
        let request = provisioning::Request {
            mode: provisioning::Mode::Create,
            provider: "acme".to_owned(),
            issuer: "https://idp.test".to_owned(),
            subject_sha256: provisioning::subject_sha256("s"),
            email: Some("a@x.test".to_owned()),
            user_id: None,
            email_verified: None,
            claims: serde_json::Map::new(),
        };
        let provisioned = core.provision_federated_user(t, &request).await.unwrap();
        assert_eq!(provisioned.outcome, provisioning::Outcome::Created);
        let check = impersonation::Check {
            actor: impersonation::Actor {
                user_id: u,
                node: t,
                assignment: t,
            },
            target: impersonation::Target {
                user_id: Uuid::now_v7(),
                assignment: None,
            },
            mode: "read-only",
        };
        assert!(core.impersonation_check(t, &check).await.unwrap().allow);
        let reservation = plans::Reservation {
            tenant_id: t,
            actor: u,
            amr: "oidc".to_owned(),
            operation: "requestUserInvitation".to_owned(),
            request_digest: "0".repeat(64),
        };
        let plan = Uuid::now_v7();
        assert_eq!(
            core.reserve_plan(plan, &reservation).await.unwrap(),
            plans::Reserved::Reserved
        );
        core.plan_outcome(plan, t, 202, &[]).await.unwrap();
        let secret = core.oidc_client_secret(t, "acme").await.unwrap();
        assert_eq!(secret.expose(), "s3cret-value");
        assert_eq!(format!("{secret:?}"), "<redacted>");
        let body = seen
            .lock()
            .unwrap()
            .iter()
            .find(|(_, p, _)| p == OIDC_CLIENT_READS)
            .map(|(_, _, b)| b.clone())
            .unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&body).unwrap(),
            serde_json::json!({"tenantId": t, "provider": "acme"}),
            "the body is exactly tenantId and provider"
        );
        let called: BTreeSet<(String, String)> = seen
            .lock()
            .unwrap()
            .iter()
            .map(|(m, p, _)| (m.clone(), pattern_of(p)))
            .collect();
        let table: BTreeSet<(String, String)> =
            ROUTES.iter().map(|(m, p)| ((*m).to_owned(), (*p).to_owned())).collect();
        assert_eq!(called, table);
    }

    /// kn-dev spec p4/02 C14: a `SERVICE` principal has no email (`null`), may be retired, and
    /// reads as a principal all the same; its name is its display name.
    #[test]
    fn principal_client_reads_a_service_row() {
        let row = r#"{"userId":"00000000-0000-7000-8000-000000000002","tenantId":"00000000-0000-7000-8000-000000000001","email":null,"userType":"SERVICE","status":"ACTIVE","statusChangedAt":"2026-01-01T00:00:00Z","profileId":"00000000-0000-7000-8000-000000000003","profileName":"module-i","displayName":"Example module","systemPermissions":["API_ACCESS"],"platformAdmin":false,"retiredAt":null}"#;
        let principal: Principal = serde_json::from_str(row).unwrap();
        assert_eq!(principal.email, None);
        assert_eq!(principal.user_type, SERVICE);
        assert_eq!(principal.name(), "Example module");
        assert!(principal.is_active_service());
        assert!(!principal.is_active_internal());
        let retired = row.replace(r#""retiredAt":null"#, r#""retiredAt":"2026-02-01T00:00:00Z""#);
        let principal: Principal = serde_json::from_str(&retired).unwrap();
        assert!(principal.retired_at.is_some());
        assert!(!principal.is_active_service());
        let internal = row
            .replace(r#""email":null"#, r#""email":"a@x.test""#)
            .replace("SERVICE", "INTERNAL")
            .replace(r#","retiredAt":null"#, "");
        let principal: Principal = serde_json::from_str(&internal).unwrap();
        assert_eq!(principal.email.as_deref(), Some("a@x.test"));
        assert!(!principal.is_active_service());
    }

    /// C23: `/logins` sends the tenant id only.
    #[tokio::test]
    async fn logins_sends_tenant_id_only() {
        let seen: Seen = Arc::default();
        let url = serve(Router::new().fallback(any(record)).with_state(seen.clone())).await;
        let core = HttpCore::new(url, Secret::new("t".repeat(32)), Duration::from_secs(5)).unwrap();
        let (t, u) = (Uuid::now_v7(), Uuid::now_v7());
        core.record_login(t, u).await.unwrap();
        let body: serde_json::Value = serde_json::from_str(&seen.lock().unwrap()[0].2).unwrap();
        assert_eq!(body, serde_json::json!({ "tenantId": t }));
    }

    /// Rule 8: a core that never answers is a timeout, not a hang.
    #[tokio::test]
    async fn every_call_has_a_timeout() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        // Accepts and never answers.
        tokio::spawn(async move {
            let mut held = Vec::new();
            while let Ok((socket, _)) = listener.accept().await {
                held.push(socket);
            }
        });
        let url = Url::parse(&format!("http://{address}")).unwrap();
        let core = HttpCore::new(url, Secret::new("t".repeat(32)), Duration::from_millis(100)).unwrap();
        let (t, u) = (Uuid::now_v7(), Uuid::now_v7());
        let started = std::time::Instant::now();
        assert!(matches!(core.tenants().await, Err(CoreError::Unavailable(_))));
        assert!(matches!(core.principal(t, u).await, Err(CoreError::Unavailable(_))));
        assert!(matches!(core.lookup(t, "x").await, Err(CoreError::Unavailable(_))));
        assert!(matches!(core.record_login(t, u).await, Err(CoreError::Unavailable(_))));
        assert!(matches!(core.tenant(t).await, Err(CoreError::Unavailable(_))));
        assert!(matches!(
            core.principal_at(t, u, At::Root).await,
            Err(CoreError::Unavailable(_))
        ));
        assert!(matches!(
            core.record_assignment_use(t, u).await,
            Err(CoreError::Unavailable(_))
        ));
        assert!(matches!(
            core.org_node_subtree(t, u).await,
            Err(CoreError::Unavailable(_))
        ));
        assert!(matches!(
            core.sign_in_data(t, sign_in::Query::default(), &[]).await,
            Err(sign_in::SignInDataError::Unavailable(_))
        ));
        assert!(started.elapsed() < Duration::from_secs(3));
    }
}
