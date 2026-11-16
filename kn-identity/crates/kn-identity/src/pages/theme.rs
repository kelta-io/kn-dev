//! The tenant theme on every tenant page (kn-dev spec p5/02 → The theme on every tenant page):
//! `style.css` reads custom properties `--kn-<token>`, and a theme adds `<style id="kn-theme">` with
//! their values. kn-identity re-checks every value before writing it, because a style element is a
//! sink (review finding 14), and parses each logo URL again (WHATWG), writing only the serialized
//! URL it checked.

use std::sync::LazyLock;

use url::Url;

use crate::core_client::sign_in::Theme;

/// kn-protocol's `schemas/ui/ui-theme-tokens.v1.schema.json`, vendored: the token names come from
/// it (review finding 15), not from a hand-kept list.
pub const TOKENS_SCHEMA: &str = include_str!("../../schemas/ui-theme-tokens.v1.schema.json");

/// The token names, in the schema's order (`$defs.colorMap.required`, then any optional property).
static TOKEN_NAMES: LazyLock<Vec<String>> = LazyLock::new(|| {
    let schema: serde_json::Value = serde_json::from_str(TOKENS_SCHEMA).unwrap_or_else(|error| {
        tracing::error!(%error, "the theme token schema does not parse");
        serde_json::Value::Null
    });
    let map = &schema["$defs"]["colorMap"];
    let mut names: Vec<String> = map["required"]
        .as_array()
        .map(|names| names.iter().filter_map(|n| n.as_str().map(str::to_owned)).collect())
        .unwrap_or_default();
    if let Some(properties) = map["properties"].as_object() {
        for name in properties.keys() {
            if !names.contains(name) {
                names.push(name.clone());
            }
        }
    }
    names
});

/// The token names kn-identity knows.
pub fn token_names() -> &'static [String] {
    &TOKEN_NAMES
}

/// What a theme adds to a page.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Look {
    /// The exact text of `<style id="kn-theme">`.
    pub style: Option<String>,
    /// `system` mode: `<meta name="color-scheme" content="light dark">`.
    pub color_scheme: bool,
    /// The logo, when one passed the checks.
    pub logo: Option<Logo>,
}

/// The brand logo, serialized URLs only.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Logo {
    /// The `<img>`'s `src`.
    pub src: String,
    /// `system` mode's dark logo: a `<picture>` source for `prefers-color-scheme: dark`.
    pub dark_source: Option<String>,
    /// The origins of both, for `img-src`.
    pub origins: Vec<String>,
}

impl Look {
    /// The built-in look: no theme style, no logo.
    pub fn built_in() -> Self {
        Self::default()
    }

    /// `theme`'s look. A token value that is not `#rrggbb` fails the whole theme: no style and no
    /// logo, `ERROR` `theme.invalid` with the theme's name, never the value.
    pub fn of(theme: &Theme) -> Self {
        let (Some(light), Some(dark)) = (declarations(&theme.tokens.light), declarations(&theme.tokens.dark)) else {
            return invalid(theme);
        };
        let (style, color_scheme) = match theme.default_mode.as_str() {
            "light" => (format!(":root{{{light}}}"), false),
            "dark" => (format!(":root{{{dark}}}"), false),
            "system" => (
                format!(":root{{{light}}}@media (prefers-color-scheme: dark){{:root{{{dark}}}}}"),
                true,
            ),
            _ => return invalid(theme),
        };
        let logo = theme.logo.as_ref().and_then(|logo| {
            let light = logo.light.as_deref().and_then(checked_url);
            let dark = logo.dark.as_deref().and_then(checked_url);
            let (src, dark_source) = match theme.default_mode.as_str() {
                "light" => (light?, None),
                "dark" => (dark.or(light)?, None),
                _ => match (light, dark) {
                    (Some(light), dark) => (light, dark),
                    (None, Some(dark)) => (dark, None),
                    (None, None) => return None,
                },
            };
            let mut origins = vec![src.origin().ascii_serialization()];
            if let Some(dark) = &dark_source {
                let origin = dark.origin().ascii_serialization();
                if !origins.contains(&origin) {
                    origins.push(origin);
                }
            }
            Some(Logo {
                src: src.to_string(),
                dark_source: dark_source.map(|u| u.to_string()),
                origins,
            })
        });
        Self {
            style: Some(style),
            color_scheme,
            logo,
        }
    }
}

fn invalid(theme: &Theme) -> Look {
    tracing::error!(event = "theme.invalid", theme = %theme.name, "theme.invalid: a theme token is not a #rrggbb color");
    Look::built_in()
}

/// `--kn-<token>:#rrggbb` for each known token of `map`, joined by `;`; `None` when a known
/// token's value is not a lower-case `#rrggbb`. Unknown names are skipped.
fn declarations(map: &std::collections::BTreeMap<String, serde_json::Value>) -> Option<String> {
    let mut out = Vec::new();
    for name in token_names() {
        let Some(value) = map.get(name) else {
            continue;
        };
        let value = value.as_str().filter(|v| is_color(v))?;
        out.push(format!("--kn-{name}:{value}"));
    }
    Some(out.join(";"))
}

/// `^#[0-9a-f]{6}$`.
pub fn is_color(value: &str) -> bool {
    value.len() == 7
        && value.starts_with('#')
        && value[1..]
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// A logo URL as kn-identity writes it: WHATWG-parsed, `https`, a host, no userinfo.
pub fn checked_url(raw: &str) -> Option<Url> {
    let url = Url::parse(raw).ok()?;
    (url.scheme() == "https" && url.host().is_some() && url.username().is_empty() && url.password().is_none())
        .then_some(url)
}
