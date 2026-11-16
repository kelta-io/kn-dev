//! Write checks that compare one setting's value with another stored value (kn-dev spec p4/14
//! C2), and the one decision both core and the edge take from the same stored values: whether
//! isolated module UI is on, and on which origin.
//!
//! - **The isolated origin** (`edge.isolated-ui.origin`, kn-edge's package) may not be the app's
//!   origin (`platform.public-base-url`'s) or the issuer's, and its host may not be the issuer's
//!   host: [`check_write`] refuses it with `ISOLATED_ORIGIN_SHARED`. The same check refuses a
//!   `platform.public-base-url` whose origin is the stored isolated origin, so the rule holds
//!   whichever of the two is written last.
//! - **Isolated UI is on** ([`isolated_origin`]) only while the stored origin is set, is not
//!   shared, and the stored `edge.response-headers` has an `isolated-ui` profile. Off, a tenant
//!   version's UI is the install blocker `MODULE_UI_ISOLATION_UNAVAILABLE`, the manifest's
//!   `isolatedModules` is empty and the isolated file route serves nothing.

use serde_json::Value;
use url::Url;

use crate::service::SettingsFailure;

/// The isolated origin (kn-edge's package; kn-dev spec p4/14 C2).
pub const ISOLATED_UI_ORIGIN: &str = "edge.isolated-ui.origin";
/// The app's public base URL.
pub const PUBLIC_BASE_URL: &str = "platform.public-base-url";
/// kn-edge's response-header profiles.
pub const RESPONSE_HEADERS: &str = "edge.response-headers";
/// The profile of the isolated file route (C6).
pub const ISOLATED_UI_PROFILE: &str = "isolated-ui";
/// `meta.reason` of the refusal.
pub const ISOLATED_ORIGIN_SHARED: &str = "ISOLATED_ORIGIN_SHARED";

/// The origin of `url` (`scheme://host[:port]`, the default port left out); `None` for a blank
/// value or one that is not an absolute `http`/`https` URL.
pub fn origin_of(url: &str) -> Option<String> {
    let url = Url::parse(url.trim()).ok()?;
    if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none_or(str::is_empty) {
        return None;
    }
    Some(url.origin().ascii_serialization())
}

fn host_of(url: &str) -> Option<String> {
    Url::parse(url.trim()).ok()?.host_str().map(str::to_ascii_lowercase)
}

/// Whether the isolated origin value `isolated` is the app's or the issuer's origin, or sits on
/// the issuer's host. A blank value shares nothing.
pub fn shared(isolated: &str, public_base_url: &str, issuer: Option<&str>) -> bool {
    let Some(origin) = origin_of(isolated) else {
        return false;
    };
    let app = origin_of(public_base_url);
    let issuer_origin = issuer.and_then(origin_of);
    let issuer_host = issuer.and_then(host_of);
    app.as_deref() == Some(origin.as_str())
        || issuer_origin.as_deref() == Some(origin.as_str())
        || (issuer_host.is_some() && host_of(isolated) == issuer_host)
}

/// Whether `headers` (an `edge.response-headers` value) holds the `isolated-ui` profile.
pub fn has_isolated_profile(headers: Option<&Value>) -> bool {
    headers
        .and_then(Value::as_object)
        .is_some_and(|profiles| profiles.get(ISOLATED_UI_PROFILE).is_some_and(Value::is_object))
}

/// The isolated origin while isolated UI is on (C2), else `None`: the stored origin set and not
/// [`shared`], and an `isolated-ui` profile in the stored response headers.
pub fn isolated_origin(
    isolated: &str,
    public_base_url: &str,
    headers: Option<&Value>,
    issuer: Option<&str>,
) -> Option<String> {
    let origin = origin_of(isolated)?;
    if shared(isolated, public_base_url, issuer) || !has_isolated_profile(headers) {
        return None;
    }
    Some(origin)
}

fn text(view: &kn_settings::View, key: &str) -> String {
    view.get_or::<String>(key, String::new())
}

/// [`isolated_origin`] of the platform view `view`.
pub fn isolated_origin_of(view: &kn_settings::View, issuer: Option<&str>) -> Option<String> {
    let headers = view.get::<Value>(RESPONSE_HEADERS).ok();
    isolated_origin(
        &text(view, ISOLATED_UI_ORIGIN),
        &text(view, PUBLIC_BASE_URL),
        headers.as_ref(),
        issuer,
    )
}

/// The cross-value check of a platform write of `key` to `value` (C2), against the other values
/// of `view`: [`SettingsFailure::Shared`] when the isolated origin would be the app's or the
/// issuer's. Every other key passes.
pub fn check_write(
    key: &str,
    value: &Value,
    view: &kn_settings::View,
    issuer: Option<&str>,
) -> Result<(), SettingsFailure> {
    let written = value.as_str().unwrap_or_default();
    let refused = match key {
        ISOLATED_UI_ORIGIN => shared(written, &text(view, PUBLIC_BASE_URL), issuer),
        PUBLIC_BASE_URL => {
            let isolated = text(view, ISOLATED_UI_ORIGIN);
            origin_of(&isolated).is_some() && origin_of(&isolated) == origin_of(written)
        }
        _ => false,
    };
    if refused {
        return Err(SettingsFailure::Shared {
            key: key.to_owned(),
            reason: ISOLATED_ORIGIN_SHARED,
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const ISSUER: Option<&str> = Some("https://auth.app.example/");

    #[test]
    fn isolated_origin_is_not_the_app_or_issuer_origin() {
        let app = "https://app.example";
        // The app's origin, with or without a path or default port.
        assert!(shared("https://app.example", app, ISSUER));
        assert!(shared("https://app.example:443", "https://app.example/base", ISSUER));
        // The issuer's origin, and any port of the issuer's host.
        assert!(shared("https://auth.app.example", app, ISSUER));
        assert!(shared("https://auth.app.example:8443", app, ISSUER));
        // The all-in-one stack: the issuer base under /auth on the app's origin.
        assert!(shared("http://localhost:8080", "", Some("http://localhost:8080/auth")));
        // A host of its own.
        assert!(!shared("https://kelta-modules.example", app, ISSUER));
        assert!(!shared(
            "http://module-ui.localhost:8080",
            "http://localhost:8080",
            Some("http://localhost:8080/auth")
        ));
        // Blank shares nothing (it turns isolated UI off).
        assert!(!shared("", app, ISSUER));
        // And on: the origin, only with the profile.
        let headers = json!({"isolated-ui": {"X-Content-Type-Options": "nosniff"}, "api": {}});
        assert_eq!(
            isolated_origin("https://kelta-modules.example", app, Some(&headers), ISSUER).as_deref(),
            Some("https://kelta-modules.example")
        );
        assert_eq!(
            isolated_origin("https://app.example", app, Some(&headers), ISSUER),
            None
        );
        assert_eq!(isolated_origin("", app, Some(&headers), ISSUER), None);
        assert_eq!(
            isolated_origin("https://kelta-modules.example", app, Some(&json!({"api": {}})), ISSUER),
            None
        );
        assert_eq!(
            isolated_origin("https://kelta-modules.example", app, None, ISSUER),
            None
        );
    }

    #[test]
    fn public_base_url_may_not_take_the_isolated_origin() {
        // `check_write` against a platform view of stored values.
        let view = |isolated: &str, public: &str| {
            use kn_settings::{Definition, Exposure, Layers, PlatformValue, Registry, Scope, View};
            let pairs = [(ISOLATED_UI_ORIGIN, isolated), (PUBLIC_BASE_URL, public)];
            let registry = Registry::from_layers(Layers {
                definitions: pairs
                    .iter()
                    .map(|(key, _)| Definition {
                        key: (*key).into(),
                        label: (*key).into(),
                        description: String::new(),
                        category: "test".into(),
                        schema: json!({"type": "string"}),
                        default: json!(""),
                        allowed_scopes: vec![Scope::Platform],
                        exposure: Exposure::Platform,
                        write_permission: kn_settings::DEFAULT_WRITE_PERMISSION.into(),
                        user_editable: false,
                        guard: false,
                        protected: false,
                        local: false,
                        owner: "core".into(),
                    })
                    .collect(),
                tiers: Vec::new(),
                values: pairs
                    .iter()
                    .map(|(key, value)| PlatformValue {
                        scope: Scope::Platform,
                        tier_id: None,
                        key: (*key).into(),
                        value: json!(value),
                    })
                    .collect(),
                tenant: None,
            });
            View::new(std::sync::Arc::new(registry), None)
        };
        let stored = view("https://kelta-modules.example", "https://app.example");
        let refused = check_write(
            PUBLIC_BASE_URL,
            &json!("https://kelta-modules.example/"),
            &stored,
            ISSUER,
        );
        assert!(
            matches!(&refused, Err(SettingsFailure::Shared { key, reason }) if key == PUBLIC_BASE_URL && *reason == ISOLATED_ORIGIN_SHARED),
            "{refused:?}"
        );
        assert!(check_write(PUBLIC_BASE_URL, &json!("https://app2.example"), &stored, ISSUER).is_ok());
        // With no isolated origin stored, any public base URL passes.
        let unset = view("", "");
        assert!(check_write(PUBLIC_BASE_URL, &json!("https://app.example"), &unset, ISSUER).is_ok());
        // The isolated origin write is checked against the stored public base URL too.
        let refused = check_write(ISOLATED_UI_ORIGIN, &json!("https://app.example"), &stored, ISSUER);
        assert!(matches!(refused, Err(SettingsFailure::Shared { .. })));
        assert!(check_write(ISOLATED_UI_ORIGIN, &json!("https://auth.app.example"), &stored, ISSUER).is_err());
        assert!(check_write(ISOLATED_UI_ORIGIN, &json!("https://other.example"), &stored, ISSUER).is_ok());
        assert!(check_write("edge.trusted-proxies", &json!([]), &stored, ISSUER).is_ok());
    }
}
