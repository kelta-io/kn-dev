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

/// The kinds this release renders a section for and checks at the post.
pub const SERVED_KINDS: [&str; 1] = [PASSWORD_KIND];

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
    /// The provider row's name, for a kind that needs one.
    pub provider: Option<String>,
    /// The MFA rule (served by slice 05).
    pub mfa: serde_json::Value,
}

impl SignInMethod {
    /// Whether it signs in users of `user_type`.
    pub fn signs_in(&self, user_type: &str) -> bool {
        self.user_types.iter().any(|t| t == user_type)
    }

    /// Whether this release serves its kind.
    pub fn is_served(&self) -> bool {
        SERVED_KINDS.contains(&self.kind.as_str())
    }

    /// The seeded `password` row (core's package seed: `INTERNAL` and `PORTAL`), for tests.
    #[cfg(test)]
    pub(crate) fn seeded_password() -> Self {
        Self {
            name: "password".to_owned(),
            kind: PASSWORD_KIND.to_owned(),
            label: None,
            position: 100,
            user_types: vec![INTERNAL.to_owned(), "PORTAL".to_owned()],
            provider: None,
            mfa: serde_json::json!({ "required": "never" }),
        }
    }
}

impl SignInData {
    /// The `password` method offered to `INTERNAL` users, if any (spec p5/02 → Password post and
    /// direct login).
    pub fn password_method(&self) -> Option<&SignInMethod> {
        self.methods
            .iter()
            .find(|m| m.kind == PASSWORD_KIND && m.signs_in(INTERNAL))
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

/// `GET /internal/identity/sign-in/{tenant}?locales=…` over HTTP.
pub(crate) async fn read(core: &HttpCore, tenant: Uuid, locales: &[String]) -> Result<SignInData, SignInDataError> {
    let mut url = core
        .url(&format!("/internal/identity/sign-in/{tenant}"))
        .map_err(|e| SignInDataError::Unavailable(e.to_string()))?;
    if !locales.is_empty() {
        url.query_pairs_mut().append_pair("locales", &locales.join(","));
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
            "methods":[{"name":"password","kind":"password","label":null,"position":100,
            "userTypes":["INTERNAL","PORTAL"],"provider":null,"mfa":{"required":"never"}}],
            "theme":null,"locale":"en","messages":{"module.kn-identity.sign-in.heading":"Sign In"}}"#,
        )
        .unwrap();
        assert_eq!(data.methods, vec![SignInMethod::seeded_password()]);
        assert!(data.password_method().is_some());
    }
}
