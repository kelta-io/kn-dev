//! The sign-in data read (kn-dev spec p5/02 → Sign-in data): `GET
//! /internal/identity/sign-in/{tenantId}?locales=…` on core's internal listener, the tenant's
//! enabled sign-in methods, its tenant-scope theme and its identity copy, read on every tenant page
//! render and password check (C7: no cache, so nothing to invalidate). Bounded by
//! `identity.core-call.timeout-ms` and [`MAX_SIGN_IN_DATA_BYTES`].

use std::collections::BTreeMap;

use serde::Deserialize;
use uuid::Uuid;

use super::HttpCore;

/// The route, as [`super::ROUTES`] names it.
pub const SIGN_IN_DATA: &str = "/internal/identity/sign-in/{tenantId}";

/// The answer's cap (kn-protocol `sign-in-data.v1`: at most 256 KiB).
pub const MAX_SIGN_IN_DATA_BYTES: usize = 256 * 1024;

/// The user type the sign-in page serves (spec p5/02: slice 10 adds `PORTAL`'s own page).
pub const INTERNAL: &str = "INTERNAL";

/// The `password` kind, the only kind this release serves.
pub const PASSWORD_KIND: &str = "password";

/// The `oidc` kind (kn-dev spec p5/06): a federated sign-in at an external OpenID Provider.
pub const OIDC_KIND: &str = "oidc";

/// The `magic-link` kind (kn-dev spec p5/10): a mailed sign-in link, for `PORTAL` users only.
pub const MAGIC_LINK_KIND: &str = "magic-link";

/// The portal user type (kn-dev spec p5/10).
pub const PORTAL: &str = "PORTAL";

/// The kinds this release renders a section for and checks at the post.
pub const SERVED_KINDS: [&str; 3] = [PASSWORD_KIND, OIDC_KIND, MAGIC_LINK_KIND];

/// One tenant's sign-in data (kn-protocol `schemas/internal/sign-in-data.v1`). Unknown members
/// are ignored: a later minor version may add optional ones.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SignInData {
    /// The tenant.
    pub tenant_id: Uuid,
    /// `false` when the tenant has no `auth-methods` row at all (a platform fault): the sign-in
    /// form answers its `503` page.
    pub seeded: bool,
    /// The enabled methods, ordered by `position`, then `name`.
    pub methods: Vec<SignInMethod>,
    /// The tenant-scope active theme, or none.
    pub theme: Option<Theme>,
    /// The locale the copy is in.
    pub locale: String,
    /// The copy: kn-identity's packaged keys and the methods' label rows. A plural map is read as
    /// its `other` form (core sends that already); any other non-text value is dropped, so the
    /// key takes the packaged text.
    #[serde(deserialize_with = "texts")]
    pub messages: BTreeMap<String, String>,
    /// The node the answer was resolved at (kn-dev spec p9/08 R14), `None` for the root. A core
    /// older than v1.5 sends neither this nor `brandName`: both read as `None`.
    #[serde(default)]
    pub org_node_id: Option<Uuid>,
    /// The effective `ui.brand.name` at that node, `None` when unset: the pages then show the
    /// tenant's name. Read through [`SignInData::brand_name`], which re-checks it.
    #[serde(default)]
    pub brand_name: Option<String>,
    /// (v1.6, kn-dev spec p9/09 R20) The discovery node's path, nearest first, the root last:
    /// `[root]` without a discovery node. An empty path (an older core) holds only the root.
    #[serde(default)]
    pub discovery_path: Vec<Uuid>,
    /// (v1.6, R21) The tenant has an `ACTIVE` email domain with a `signInMethod`: the page renders
    /// `form#home-realm`.
    #[serde(default)]
    pub home_realm_form: bool,
    /// (v1.6, R21, R22) The answer to the `homeRealmDomain` parameter, `None` on every miss.
    #[serde(default)]
    pub home_realm: Option<HomeRealm>,
}

/// A discovered email domain (kn-protocol `sign-in-data.v1` `homeRealm`, kn-dev spec p9/09 R21).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HomeRealm {
    /// The domain.
    pub domain: String,
    /// Its node.
    pub org_node_id: Uuid,
    /// The `signInMethod` it names: an enabled, ready method of the answer.
    pub method: String,
}

/// What a sign-in data read asks for besides the tenant and the locales (kn-dev spec p9/08 R14,
/// p9/09 R20, R21).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Query<'a> {
    /// The branding node (`orgNode`): theme, copy and brand name. Never chooses a method.
    pub org_node: Option<Uuid>,
    /// The discovery node (`discoveryNode`): only from trusted inputs (R20).
    pub discovery_node: Option<Uuid>,
    /// A mail domain to discover (`homeRealmDomain`, R21): the part after an email's last `@`,
    /// lower-cased, never the address.
    pub home_realm_domain: Option<&'a str>,
}

impl<'a> Query<'a> {
    /// Branding at `node`.
    pub fn branded(node: Option<Uuid>) -> Self {
        Self {
            org_node: node,
            ..Self::default()
        }
    }
}

/// The text of one `messages` value: a string, or a plural map's `other`.
pub fn text_of(value: &serde_json::Value) -> Option<&str> {
    match value {
        serde_json::Value::String(text) => Some(text),
        serde_json::Value::Object(forms) => forms.get("other").and_then(serde_json::Value::as_str),
        _ => None,
    }
}

fn texts<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<BTreeMap<String, String>, D::Error> {
    let raw = BTreeMap::<String, serde_json::Value>::deserialize(deserializer)?;
    Ok(raw
        .iter()
        .filter_map(|(key, value)| text_of(value).map(|text| (key.clone(), text.to_owned())))
        .collect())
}

/// One enabled `auth-methods` row.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SignInMethod {
    /// (v1.6, kn-dev spec p9/09 R34) The `auth-methods` row's id: a session and a grant record it.
    pub id: Uuid,
    /// The natural key: the section's anchor and the audit entries' `authMethod`.
    pub name: String,
    /// The kind (`password`).
    pub kind: String,
    /// The visible name, or none for the kind's packaged copy.
    pub label: Option<String>,
    /// The order.
    pub position: u32,
    /// The user types it signs in.
    pub user_types: Vec<String>,
    /// The profiles it is offered to; `None` offers it to every profile (kn-dev spec p5/06 C15).
    #[serde(default)]
    pub profiles: Option<Vec<String>>,
    /// The provider row's name, for a kind that needs one.
    pub provider: Option<String>,
    /// The MFA rule (served by slice 05).
    pub mfa: serde_json::Value,
    /// An `oidc` method's provider, ready (kn-dev spec p5/06 → Sign-in data).
    #[serde(default)]
    pub oidc: Option<OidcProvider>,
    /// (v1.6, kn-dev spec p9/09 R12) The node a node-bound `oidc` method is bound to (the method
    /// node); `None` for a tenant-wide method, whose method node is the root.
    #[serde(default)]
    pub org_node_id: Option<Uuid>,
}

/// The provider an `oidc` method names (kn-protocol `sign-in-data.v1` `$defs/oidc`): its settings
/// and discovered endpoints. No secret: the client secret is opened through core's capability
/// `identity.oidc-client` once per callback.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OidcProvider {
    /// The button's `{provider}`.
    pub display_name: String,
    /// The provider's issuer (the ID token's `iss`, byte for byte).
    pub issuer: String,
    /// This tenant's client id at the provider.
    pub client_id: String,
    /// The scopes asked, `openid` among them.
    pub scopes: Vec<String>,
    /// `verified-email`, `confirm-password` or `never`.
    pub link_rule: String,
    /// `claim` (trust `email_verified`) or `asserted` (every email is verified).
    pub email_trust: String,
    /// Where the start sends the browser.
    pub authorization_endpoint: String,
    /// The token request's endpoint.
    pub token_endpoint: String,
    /// The provider's keys.
    pub jwks_uri: String,
    /// `client_secret_basic` or `client_secret_post`.
    pub token_endpoint_auth_method: String,
    /// The ID token algorithms accepted (`RS256`, `PS256`, `ES256`).
    pub id_token_signing_algs: Vec<String>,
    /// RFC 9207: the callback must carry `iss`.
    pub iss_parameter_supported: bool,
    /// Just-in-time provisioning, or none (v1.2, kn-dev spec p5/07): which call the callback
    /// makes and which claims it sends; core evaluates the rules.
    #[serde(default)]
    pub provisioning: Option<super::provisioning::Provisioning>,
    /// (v1.6, kn-dev spec p9/09 R15) A node-bound provider's `ACTIVE` email domains at its node
    /// or below; `None` on a tenant-wide provider.
    #[serde(default)]
    pub email_domains: Option<Vec<String>>,
    /// (v1.7, kn-dev spec p10/14 R1) An invited user's first sign-in activates them.
    #[serde(default)]
    pub activate_pending: bool,
    /// (v1.7, R15) Sent space-joined as `acr_values` at every start.
    #[serde(default)]
    pub acr_values: Vec<String>,
    /// (v1.7, R18) The provider may post a back-channel logout token.
    #[serde(default)]
    pub backchannel_logout: bool,
    /// (v1.7, R28) The cap, in seconds, on a session and refresh family it opened.
    #[serde(default)]
    pub session_max_age_seconds: Option<u64>,
}

impl SignInMethod {
    /// Whether it signs in users of `user_type`.
    pub fn signs_in(&self, user_type: &str) -> bool {
        self.user_types.iter().any(|t| t == user_type)
    }

    /// Whether this release serves its kind (an `oidc` method only with its provider).
    pub fn is_served(&self) -> bool {
        SERVED_KINDS.contains(&self.kind.as_str()) && (self.kind != OIDC_KIND || self.oidc.is_some())
    }

    /// Whether it is offered to a user of `user_type` whose profile is `profile` (kn-dev spec p5/02
    /// C12, p5/06 C15): the type is in `userTypes`, and `profiles` is absent or holds the profile.
    pub fn offers(&self, user_type: &str, profile: Option<&str>) -> bool {
        self.signs_in(user_type)
            && self
                .profiles
                .as_ref()
                .is_none_or(|names| profile.is_some_and(|p| names.iter().any(|n| n == p)))
    }

    /// The seeded `password` row (core's package seed: `INTERNAL` and `PORTAL`), for tests.
    #[cfg(test)]
    pub(crate) fn seeded_password() -> Self {
        Self {
            id: Uuid::from_u128(0x5e_ed),
            name: "password".to_owned(),
            kind: PASSWORD_KIND.to_owned(),
            label: None,
            position: 100,
            user_types: vec![INTERNAL.to_owned(), "PORTAL".to_owned()],
            profiles: None,
            provider: None,
            mfa: serde_json::json!({ "required": "never" }),
            oidc: None,
            org_node_id: None,
        }
    }
}

/// The longest brand name (`ui.brand.name`, kn-dev spec p9/08: 1–100 characters).
pub const MAX_BRAND_NAME_CHARS: usize = 100;

/// Whether `name` is a brand name the definition admits: 1–100 characters, none a control or
/// format character (`\p{Cc}`, `\p{Cf}`: no bidi override). Core checks it at the write; the
/// pages check it again, as they do a theme's tokens.
pub fn brand_name_ok(name: &str) -> bool {
    use unicode_general_category::{GeneralCategory, get_general_category};
    let count = name.chars().count();
    (1..=MAX_BRAND_NAME_CHARS).contains(&count)
        && !name.trim().is_empty()
        && name.chars().all(|c| {
            !matches!(
                get_general_category(c),
                GeneralCategory::Control | GeneralCategory::Format
            )
        })
}

impl SignInData {
    /// The brand name the pages show in place of the tenant's name (kn-dev spec p9/08 R16), when
    /// it is set and passes [`brand_name_ok`]; any other value is dropped, and the tenant's name
    /// shows.
    pub fn brand_name(&self) -> Option<&str> {
        self.brand_name.as_deref().filter(|name| brand_name_ok(name))
    }

    /// The `password` method offered to `INTERNAL` users, if any (spec p5/02 → Password post and
    /// direct login).
    pub fn password_method(&self) -> Option<&SignInMethod> {
        self.methods
            .iter()
            .find(|m| m.kind == PASSWORD_KIND && m.signs_in(INTERNAL))
    }

    /// The method whose id is `id` (kn-dev spec p9/09 R34): a recorded method is found by id,
    /// never again by name.
    pub fn method_by_id(&self, id: Uuid) -> Option<&SignInMethod> {
        self.methods.iter().find(|m| m.id == id)
    }

    /// Whether a page whose discovery path is [`Self::discovery_path`] offers `method` (kn-dev
    /// spec p9/09 R20): a tenant-wide method always; a node-bound one only when its node is the
    /// discovery node or an ancestor of it.
    pub fn offered_here(&self, method: &SignInMethod) -> bool {
        method
            .org_node_id
            .is_none_or(|node| self.discovery_path.contains(&node))
    }

    /// The methods the page offers ([`Self::offered_here`]).
    pub fn page_methods(&self) -> Vec<SignInMethod> {
        self.methods.iter().filter(|m| self.offered_here(m)).cloned().collect()
    }

    /// The enabled `magic-link` method `name` (kn-dev spec p5/10 → The request, step 2).
    pub fn magic_link_method(&self, name: &str) -> Option<&SignInMethod> {
        self.methods
            .iter()
            .find(|m| m.name == name && m.kind == MAGIC_LINK_KIND)
    }

    /// The enabled `magic-link` method offered to a user of `user_type` holding the live
    /// assignments `live`, if any (kn-dev spec p5/10 → Terms, offered; spec p9/02 R33, p9/09 R26:
    /// it allows at least one, [`crate::assignments::allows_any`]). A tenant has at most one.
    pub fn magic_link_allowing(
        &self,
        user_type: &str,
        live: &[crate::core_client::LiveAssignment],
    ) -> Option<&SignInMethod> {
        self.methods
            .iter()
            .find(|m| m.kind == MAGIC_LINK_KIND && crate::assignments::allows_any(m, user_type, live))
    }

    /// The enabled `magic-link` method offered to a user of `user_type` with the profile
    /// `profile` and no assignment yet (the portal signup, kn-dev spec p5/11), judged on the
    /// profile alone ([`crate::assignments::method_allows`]).
    pub fn magic_link_for_profile(&self, user_type: &str, profile: &str) -> Option<&SignInMethod> {
        self.methods
            .iter()
            .find(|m| m.kind == MAGIC_LINK_KIND && crate::assignments::method_allows(m, user_type, [profile]))
    }

    /// The enabled `oidc` method `name` offered to `INTERNAL` users, with its ready provider
    /// (kn-dev spec p5/06 → Start step 2, Callback step 6).
    pub fn oidc_method(&self, name: &str) -> Option<(&SignInMethod, &OidcProvider)> {
        self.methods
            .iter()
            .filter(|m| m.name == name && m.kind == OIDC_KIND && m.signs_in(INTERNAL))
            .find_map(|m| m.oidc.as_ref().map(|p| (m, p)))
    }
}

/// A theme as the sign-in data carries it. The token maps stay untyped so one bad value fails
/// only the theme (kn-identity re-checks every token), never the whole read.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Theme {
    /// The `ui-themes` row's name (logged on a bad token, never a value).
    pub name: String,
    /// `{light: {…}, dark: {…}}`.
    pub tokens: ThemeTokens,
    /// `light`, `dark` or `system`.
    pub default_mode: String,
    /// The logo URLs core kept (allowed image origins only), or none.
    #[serde(default)]
    pub logo: Option<ThemeLogo>,
}

/// The two token maps.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct ThemeTokens {
    /// The light mode's map.
    #[serde(default)]
    pub light: BTreeMap<String, serde_json::Value>,
    /// The dark mode's map.
    #[serde(default)]
    pub dark: BTreeMap<String, serde_json::Value>,
}

/// A theme's logo URLs.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct ThemeLogo {
    /// The light mode's logo.
    #[serde(default)]
    pub light: Option<String>,
    /// The dark mode's logo.
    #[serde(default)]
    pub dark: Option<String>,
}

/// Why the sign-in data could not be read.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum SignInDataError {
    /// `404` `{"reason":"tenant-not-active"}`.
    #[error("tenant not active")]
    TenantNotActive,
    /// `404` without that body: a core older than spec p5/02 (no route).
    #[error("route missing")]
    RouteMissing,
    /// `400`: a locale list core cannot read (a kn-identity bug).
    #[error("locales refused")]
    LocalesRefused,
    /// Unreachable, over the timeout or the cap, unreadable, or any other answer.
    #[error("unavailable: {0}")]
    Unavailable(String),
}

#[derive(Deserialize)]
struct NotFound {
    reason: Option<String>,
}

/// The answer of a `404`: tenant not active, or the route is missing.
pub(crate) fn not_found(body: &[u8]) -> SignInDataError {
    match serde_json::from_slice::<NotFound>(body) {
        Ok(NotFound { reason: Some(reason) }) if reason == "tenant-not-active" => SignInDataError::TenantNotActive,
        _ => SignInDataError::RouteMissing,
    }
}

/// `GET /internal/identity/sign-in/{tenant}?locales=…[&orgNode=…][&discoveryNode=…][&homeRealmDomain=…]`
/// over HTTP. `orgNode` is sent
/// only for a node other than the root (kn-dev spec p9/08 R14: an older core refuses it).
pub(crate) async fn read(
    core: &HttpCore,
    tenant: Uuid,
    query: Query<'_>,
    locales: &[String],
) -> Result<SignInData, SignInDataError> {
    let mut url = core
        .url(&format!("/internal/identity/sign-in/{tenant}"))
        .map_err(|e| SignInDataError::Unavailable(e.to_string()))?;
    if !locales.is_empty() {
        url.query_pairs_mut().append_pair("locales", &locales.join(","));
    }
    if let Some(node) = query.org_node.filter(|node| *node != tenant) {
        url.query_pairs_mut().append_pair("orgNode", &node.to_string());
    }
    // Kn-dev spec p9/09 R20, R21: the discovery node (a trusted input only) and a mail domain,
    // never an address.
    if let Some(node) = query.discovery_node.filter(|node| *node != tenant) {
        url.query_pairs_mut().append_pair("discoveryNode", &node.to_string());
    }
    if let Some(domain) = query.home_realm_domain {
        url.query_pairs_mut().append_pair("homeRealmDomain", domain);
    }
    let request = core
        .client
        .get(url)
        .header("authorization", format!("Bearer {}", core.token.expose()));
    let call = async {
        let mut response = request
            .send()
            .await
            .map_err(|e| SignInDataError::Unavailable(e.to_string()))?;
        let status = response.status().as_u16();
        let mut body = bytes::BytesMut::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|e| SignInDataError::Unavailable(e.to_string()))?
        {
            if body.len() + chunk.len() > MAX_SIGN_IN_DATA_BYTES {
                return Err(SignInDataError::Unavailable(format!(
                    "answer over {MAX_SIGN_IN_DATA_BYTES} bytes"
                )));
            }
            body.extend_from_slice(&chunk);
        }
        match status {
            200 => serde_json::from_slice::<SignInData>(&body).map_err(|e| SignInDataError::Unavailable(e.to_string())),
            400 => Err(SignInDataError::LocalesRefused),
            404 => Err(not_found(&body)),
            status => Err(SignInDataError::Unavailable(format!("status {status}"))),
        }
    };
    match tokio::time::timeout(core.timeout.get(), call).await {
        Ok(Ok(data)) if data.tenant_id == tenant => Ok(data),
        Ok(Ok(_)) => Err(SignInDataError::Unavailable("another tenant's answer".to_owned())),
        Ok(Err(e)) => Err(e),
        Err(_) => Err(SignInDataError::Unavailable("timed out".to_owned())),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn a_404_body_tells_an_inactive_tenant_from_a_missing_route() {
        assert_eq!(
            not_found(br#"{"reason":"tenant-not-active"}"#),
            SignInDataError::TenantNotActive
        );
        assert_eq!(not_found(b""), SignInDataError::RouteMissing);
        assert_eq!(not_found(br#"{"errors":[]}"#), SignInDataError::RouteMissing);
        assert_eq!(not_found(br#"{"reason":"other"}"#), SignInDataError::RouteMissing);
    }

    #[test]
    fn reads_the_protocol_example() {
        let data: SignInData = serde_json::from_str(
            r#"{"tenantId":"019a4b2c-3d4e-7f50-8a61-000000000001","seeded":true,
            "methods":[{"id":"00000000-0000-0000-0000-000000005eed","name":"password","kind":"password","label":null,"position":100,
            "userTypes":["INTERNAL","PORTAL"],"provider":null,"mfa":{"required":"never"}}],
            "theme":null,"locale":"en","messages":{"module.kn-identity.sign-in.heading":"Sign In"}}"#,
        )
        .unwrap();
        assert_eq!(data.methods, vec![SignInMethod::seeded_password()]);
        assert!(data.password_method().is_some());
    }

    /// kn-protocol `sign-in-data.v1` v1.1 (kn-dev spec p5/06): `profiles` on every method and the
    /// `oidc` object on an oidc method; `offers` checks the type and the profiles.
    #[test]
    fn reads_an_oidc_method_and_its_profiles() {
        let data: SignInData = serde_json::from_str(
            r#"{"tenantId":"019a4b2c-3d4e-7f50-8a61-000000000001","seeded":true,
            "methods":[{"id":"019a4b2c-3d4e-7f50-8a61-0000000000a1","name":"acme-sso","kind":"oidc","label":null,"position":50,
            "userTypes":["INTERNAL"],"profiles":["Standard"],"provider":"acme","mfa":{"required":"never"},
            "oidc":{"displayName":"Acme SSO","issuer":"https://login.example.com/acme","clientId":"kelta",
            "scopes":["email","openid","profile"],"linkRule":"confirm-password","emailTrust":"claim",
            "authorizationEndpoint":"https://login.example.com/acme/authorize",
            "tokenEndpoint":"https://login.example.com/acme/token","jwksUri":"https://login.example.com/acme/jwks",
            "tokenEndpointAuthMethod":"client_secret_basic","idTokenSigningAlgs":["RS256"],
            "issParameterSupported":true}}],
            "theme":null,"locale":"en","messages":{}}"#,
        )
        .unwrap();
        let (method, provider) = data.oidc_method("acme-sso").unwrap();
        assert!(method.is_served());
        assert_eq!(provider.client_id, "kelta");
        assert!(method.offers(INTERNAL, Some("Standard")));
        assert!(!method.offers(INTERNAL, Some("Other")));
        assert!(!method.offers(INTERNAL, None));
        assert!(!method.offers("PORTAL", Some("Standard")));
        assert!(data.oidc_method("password").is_none());
        assert!(data.password_method().is_none());
    }
}
