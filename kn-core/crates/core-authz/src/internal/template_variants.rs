//! The tenant's brand on the internal reads kn-identity and kn-notify make (kn-dev spec p5/02 C8,
//! C16, C17): the `ui-themes` row the tenant-scope value of `ui.theme.active` names (profile and
//! user values are never read: nobody is signed in), and its logo URLs filtered by the effective
//! `edge.image-origins`. The template variants answer gains `brand: {logoUrl, primaryColor}` from
//! the same row: the light logo (only from an allowed origin) and the light `primary`.

use kn_db::TenantTx;
use kn_settings::Settings;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::error::ApiError;

/// The setting naming the active theme (spec p2/23).
pub const THEME_SETTING: &str = "ui.theme.active";

/// The platform's list of image origins (spec p2/05 D11).
pub const IMAGE_ORIGINS: &str = "edge.image-origins";

/// The token the brand's color is.
pub const PRIMARY: &str = "primary";

/// The tenant's active theme row, as the sign-in data and the brand read it.
#[derive(Clone, Debug, PartialEq)]
pub struct Theme {
    /// Its natural key.
    pub name: String,
    /// The `tokens` value (`ui-theme-tokens.v1`).
    pub tokens: Value,
    /// `light`, `dark` or `system`.
    pub default_mode: String,
    /// The `logo` value as stored (`ui-theme-logo.v1`), or `null`.
    pub logo: Value,
}

/// The effective brand name (kn-dev spec p9/08 R14, R18).
pub const BRAND_NAME: &str = "ui.brand.name";

/// What a page or a mail wears at one node (kn-dev spec p9/08 R14, R18).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Branding {
    /// The node the read used, `None` for the root (an unknown node is the root, C11).
    pub org_node: Option<Uuid>,
    /// The active theme's row.
    pub theme: Option<Theme>,
    /// The effective `edge.image-origins`.
    pub origins: Vec<String>,
    /// The effective `ui.brand.name`.
    pub brand_name: Option<String>,
    /// The effective `ui.messages.set`.
    pub message_set: Option<String>,
}

/// The node `node` names in `tx`'s tenant and its path below the root (kn-dev spec p9/08 C11):
/// `(None, [])` for none, the root, or an id that names no node of the tenant, never an error.
pub async fn node_in(tx: &mut TenantTx<'_>, node: Option<Uuid>) -> Result<(Option<Uuid>, Vec<Uuid>), ApiError> {
    let Some(node) = node.filter(|node| *node != tx.tenant().as_uuid()) else {
        return Ok((None, Vec::new()));
    };
    match core_settings::nodes::path_in(tx, node)
        .await
        .map_err(|e| ApiError::from(core_metadata::WriteError::Database(e)))?
    {
        Some(path) if !path.is_empty() => Ok((Some(node), path)),
        _ => Ok((None, Vec::new())),
    }
}

/// The branding at `node` (kn-dev spec p9/08 R14, R18): the tenant's values and the node path's,
/// never a profile's or a user's (no one is signed in), then the theme row in `tx`.
pub async fn at(settings: &Settings, tx: &mut TenantTx<'_>, node: Option<Uuid>) -> Result<Branding, ApiError> {
    let (org_node, path) = node_in(tx, node).await?;
    let view = settings
        .tenant(tx.tenant())
        .await
        .map_err(|e| ApiError::internal(&e))?
        .with_nodes(path);
    let (theme, origins) = theme_of(&view, tx).await?;
    Ok(Branding {
        org_node,
        theme,
        origins,
        brand_name: view.get_or(BRAND_NAME, None),
        message_set: view.get_or(core_metadata::ui_messages::MESSAGE_SET_KEY, None),
    })
}

/// The theme the tenant-scope `ui.theme.active` names and the effective `edge.image-origins`,
/// both from the tenant's settings view (fed by `ConfigChanged`), then the row in `tx`.
pub async fn active(settings: &Settings, tx: &mut TenantTx<'_>) -> Result<(Option<Theme>, Vec<String>), ApiError> {
    let view = settings.tenant(tx.tenant()).await.map_err(|e| ApiError::internal(&e))?;
    theme_of(&view, tx).await
}

async fn theme_of(view: &kn_settings::View, tx: &mut TenantTx<'_>) -> Result<(Option<Theme>, Vec<String>), ApiError> {
    let name: Option<String> = view.get_or(THEME_SETTING, None);
    let origins: Vec<String> = view.get_or(IMAGE_ORIGINS, Vec::new());
    let Some(name) = name else {
        return Ok((None, origins));
    };
    let row: Option<(String, Value, String, Option<Value>)> =
        sqlx::query_as("SELECT name, tokens, default_mode, logo FROM ui_theme WHERE tenant_id = $1 AND name = $2")
            .bind(tx.tenant().as_uuid())
            .bind(&name)
            .fetch_optional(tx.conn())
            .await
            .map_err(|e| ApiError::from(core_metadata::WriteError::Database(e)))?;
    Ok((
        row.map(|(name, tokens, default_mode, logo)| Theme {
            name,
            tokens,
            default_mode,
            logo: logo.unwrap_or(Value::Null),
        }),
        origins,
    ))
}

/// `url` serialized when it is `https`, has no userinfo and its serialized origin is one of
/// `origins` (WHATWG URL parse), else `None`.
pub fn allowed_url(url: &str, origins: &[String]) -> Option<String> {
    let parsed = url::Url::parse(url).ok()?;
    if parsed.scheme() != "https" || !parsed.username().is_empty() || parsed.password().is_some() {
        return None;
    }
    let origin = parsed.origin().ascii_serialization();
    origins
        .iter()
        .any(|allowed| allowed.trim_end_matches('/') == origin)
        .then(|| parsed.to_string())
}

/// The logo with only its allowed URLs, or `null` when none is left.
pub fn allowed_logo(logo: &Value, origins: &[String]) -> Value {
    let mut kept = Map::new();
    for mode in ["light", "dark"] {
        if let Some(url) = logo
            .get(mode)
            .and_then(Value::as_str)
            .and_then(|url| allowed_url(url, origins))
        {
            kept.insert(mode.to_owned(), Value::String(url));
        }
    }
    if kept.is_empty() {
        Value::Null
    } else {
        Value::Object(kept)
    }
}

/// A lower-case `#rrggbb`, else `None`.
fn color(value: Option<&Value>) -> Option<String> {
    let text = value?.as_str()?;
    let digits = text.strip_prefix('#')?;
    (digits.len() == 6 && digits.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)))
        .then(|| text.to_owned())
}

/// The template variants answer's `brand` (C17; kn-dev spec p9/08 R18): the light logo from an
/// allowed origin, the light `primary` and the brand name, each `null` when unset or not allowed.
pub fn brand(theme: Option<&Theme>, origins: &[String], name: Option<&str>) -> Value {
    let logo = theme
        .and_then(|t| t.logo.get("light"))
        .and_then(Value::as_str)
        .and_then(|url| allowed_url(url, origins));
    let primary = theme.and_then(|t| color(t.tokens.get("light").and_then(|light| light.get(PRIMARY))));
    json!({ "logoUrl": logo, "primaryColor": primary, "name": name })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn theme(logo: Value) -> Theme {
        Theme {
            name: "brand".into(),
            tokens: json!({"light": {"primary": "#1d4ed8", "bg": "#ffffff"}, "dark": {"primary": "#93c5fd"}}),
            default_mode: "system".into(),
            logo,
        }
    }

    /// C17: the brand is the active theme's light logo, only from an allowed image origin, and its
    /// light `primary`; no theme, no origin or a bad value is `null`.
    #[test]
    fn brand_follows_the_active_theme_and_image_origins() {
        let origins = vec!["https://cdn.example.com".to_owned()];
        let logo = json!({"light": "https://cdn.example.com/logo.svg", "dark": "https://cdn.example.com/dark.svg"});
        assert_eq!(
            brand(Some(&theme(logo.clone())), &origins, Some("Northwind")),
            json!({"logoUrl": "https://cdn.example.com/logo.svg", "primaryColor": "#1d4ed8", "name": "Northwind"})
        );
        assert_eq!(
            brand(Some(&theme(logo.clone())), &[], None),
            json!({"logoUrl": null, "primaryColor": "#1d4ed8", "name": null}),
            "an origin edge.image-origins does not list gives no logo"
        );
        assert_eq!(
            brand(None, &origins, None),
            json!({"logoUrl": null, "primaryColor": null, "name": null})
        );
        for url in [
            "http://cdn.example.com/logo.svg",
            "https://user:pw@cdn.example.com/logo.svg",
            "https://cdn.example.com.evil.test/logo.svg",
            "https://cdn.example.com:8443/logo.svg",
            "not a url",
        ] {
            let found = brand(Some(&theme(json!({"light": url}))), &origins, None);
            assert_eq!(found["logoUrl"], Value::Null, "{url}");
        }
        let mut bad = theme(Value::Null);
        bad.tokens = json!({"light": {"primary": "red; background:url(x)"}});
        assert_eq!(
            brand(Some(&bad), &origins, None),
            json!({"logoUrl": null, "primaryColor": null, "name": null})
        );
        // The serialized URL is written, never the raw string.
        assert_eq!(
            allowed_url("https://CDN.example.com/a b.svg", &origins).as_deref(),
            Some("https://cdn.example.com/a%20b.svg")
        );
    }

    #[test]
    fn the_logo_keeps_only_allowed_urls() {
        let origins = vec!["https://cdn.example.com".to_owned()];
        let logo = json!({"light": "https://cdn.example.com/l.svg", "dark": "https://other.example.com/d.svg"});
        assert_eq!(
            allowed_logo(&logo, &origins),
            json!({"light": "https://cdn.example.com/l.svg"})
        );
        assert_eq!(allowed_logo(&logo, &[]), Value::Null);
        assert_eq!(allowed_logo(&Value::Null, &origins), Value::Null);
    }
}
