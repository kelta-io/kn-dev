//! Theme resolution (kn-dev spec p2/46 R50; the port of `@kn/ui`'s `resolveTheme`, kn-dev spec
//! p2/23 → Shell, ops/ui-portability R21, R35, R36, p2/43 R34). Pure: the manifest's theme row,
//! the caller's own values and the platform's dark preference (the host context's `appearance`)
//! answer one look, which a host draws whole (`theme.apply`). In p2/23's order:
//!
//! - mode: the caller's `ui.theme.mode`, else the theme's `defaultMode`, else `system`; `system`
//!   shows the platform's preference;
//! - density: the caller's `ui.density`, else the theme's, else `normal` (kn-dev spec
//!   ops/ui-ledger R20);
//! - tokens: the theme's complete map for the shown mode, else null (the renderer's built-in map);
//!   a token a later catalog added (`info`, ops/ui-ledger R3) that a stored theme lacks is the
//!   mode's built-in value, so a host always draws a complete map;
//! - scale: the theme's `tokens.scale` when complete and in range, else kn-protocol
//!   `ui/theme-scale-defaults.json`'s;
//! - chart: the theme's eight colours for the shown mode, else the defaults' palette;
//! - logo: the theme's `https` logo for the shown mode, else null.
//!
//! A row whose name or either token map is malformed is no theme at all: a look the host cannot
//! draw whole is not drawn. A malformed scale or palette is the default one.

use std::sync::LazyLock;

use serde_json::{Map, Value};

use crate::json::{object, str_of};

/// `@kn/ui`'s colour tokens, the required members of `ui-theme-tokens.v1`'s `colorMap`.
const COLOR_TOKENS: [&str; 17] = [
    "bg",
    "surface",
    "muted",
    "accent",
    "fg",
    "muted-fg",
    "border",
    "input-border",
    "primary",
    "primary-hover",
    "primary-fg",
    "danger",
    "danger-fg",
    "success",
    "warning",
    "info",
    "ring",
];
const MODES: [&str; 3] = ["light", "dark", "system"];
const DENSITIES: [&str; 3] = ["compact", "normal", "comfortable"];
const DEFAULT_DENSITY: &str = "normal";
/// Tokens a later catalog added: optional in a stored theme (`@kn/ui`'s `OPTIONAL_TOKENS`).
const OPTIONAL_TOKENS: [&str; 1] = ["info"];
const CHART_SLOTS: usize = 8;
const MAX_URL: usize = 2048;

/// kn-protocol `ui/theme-scale-defaults.json`: the built-in scale and chart palette.
static DEFAULTS: LazyLock<Value> = LazyLock::new(|| {
    serde_json::from_str(include_str!(
        "../../../../kn-protocol/ui/theme-scale-defaults.json"
    ))
    .unwrap_or(Value::Null)
});

/// kn-protocol `ui-theme-tokens.v1`'s example: the built-in light and dark maps (`@kn/ui`'s `LIGHT`
/// and `DARK`, which its `tokens.test.ts` holds equal).
static BUILT_IN: LazyLock<Value> = LazyLock::new(|| {
    serde_json::from_str::<Value>(include_str!(
        "../../../../kn-protocol/schemas/ui/ui-theme-tokens.v1.schema.json"
    ))
    .map(|schema| schema["examples"][0].clone())
    .unwrap_or(Value::Null)
});

fn default_scale() -> Value {
    object([
        ("typography", DEFAULTS["typography"].clone()),
        ("spacing", DEFAULTS["spacing"].clone()),
        ("radius", DEFAULTS["radius"].clone()),
    ])
}

fn is_hex(value: &Value) -> bool {
    value.as_str().is_some_and(|text| {
        text.len() == 7
            && text.starts_with('#')
            && text[1..]
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    })
}

/// A complete map of the colour tokens, each `#rrggbb` in lower case; anything else is none. An
/// optional token the map lacks is `mode`'s built-in value; one it holds must be a colour.
fn token_map(value: Option<&Value>, mode: &str) -> Option<Value> {
    let map = value?.as_object()?;
    let mut out = Map::new();
    for token in COLOR_TOKENS {
        let color = match map.get(token) {
            None if OPTIONAL_TOKENS.contains(&token) => BUILT_IN[mode].get(token)?,
            other => other.filter(|color| is_hex(color))?,
        };
        out.insert(token.to_owned(), color.clone());
    }
    Some(Value::Object(out))
}

/// The object's members, exactly `keys`, each passing `check`.
fn exactly(value: &Value, keys: &[&str], check: impl Fn(&Value) -> bool) -> bool {
    value.as_object().is_some_and(|map| {
        map.len() == keys.len() && keys.iter().all(|key| map.get(*key).is_some_and(&check))
    })
}

fn integer_in(min: i64, max: i64) -> impl Fn(&Value) -> bool {
    move |value| value.as_i64().is_some_and(|n| (min..=max).contains(&n)) && !value.is_f64()
}

/// `tokens.scale` checked as `ui-theme-tokens.v1`'s `$defs/scale` (complete, closed, in range).
fn scale(value: Option<&Value>) -> Option<Value> {
    let value = value?;
    let scale = value.as_object()?;
    let typography = scale.get("typography")?;
    if scale.len() != 3 || typography.as_object()?.len() != 4 {
        return None;
    }
    let family = |v: &Value| matches!(v.as_str(), Some("system" | "serif" | "mono"));
    let weight = |v: &Value| {
        v.as_i64()
            .is_some_and(|n| !v.is_f64() && (100..=900).contains(&n) && n % 100 == 0)
    };
    let line_height = typography["lineHeight"]
        .as_f64()
        .is_some_and(|n| (1.0..=2.0).contains(&n));
    let valid = exactly(&typography["family"], &["body", "heading", "mono"], family)
        && exactly(
            &typography["size"],
            &["xs", "sm", "base", "lg", "xl", "2xl"],
            integer_in(10, 40),
        )
        && exactly(
            &typography["weight"],
            &["regular", "medium", "semibold", "bold"],
            weight,
        )
        && exactly(&value["spacing"], &["unit"], integer_in(2, 8))
        && exactly(
            &value["radius"],
            &["none", "sm", "md", "lg"],
            integer_in(0, 32),
        )
        && line_height;
    valid.then(|| value.clone())
}

/// `tokens.chart`: eight `#rrggbb` colours per mode, else none.
fn chart(value: Option<&Value>) -> Option<(Value, Value)> {
    let list = |colors: &Value| {
        colors
            .as_array()
            .filter(|colors| colors.len() == CHART_SLOTS && colors.iter().all(is_hex))
            .map(|_| colors.clone())
    };
    let value = value?;
    Some((list(&value["light"])?, list(&value["dark"])?))
}

fn https_url(value: &Value) -> Option<&str> {
    value
        .as_str()
        .filter(|url| url.len() <= MAX_URL && url.starts_with("https://") && url.len() > 8)
}

/// The theme row's attributes: the manifest's `theme` member, a row or its attributes.
fn theme_row(manifest: &Value) -> Option<&Value> {
    let theme = manifest.get("theme").filter(|theme| theme.is_object())?;
    Some(
        theme
            .get("attributes")
            .filter(|a| a.is_object())
            .unwrap_or(theme),
    )
}

/// The look for `manifest`'s theme and the host's `appearance` (`{mode, density, prefersDark}`),
/// as `theme.apply`'s `resolved`.
pub(crate) fn resolve(manifest: &Value, appearance: Option<&Value>) -> Value {
    let appearance = appearance.unwrap_or(&Value::Null);
    let row = theme_row(manifest).and_then(|row| {
        let tokens = row.get("tokens")?;
        let light = token_map(tokens.get("light"), "light")?;
        let dark = token_map(tokens.get("dark"), "dark")?;
        str_of(row, "name").filter(|name| !name.is_empty())?;
        Some((row, tokens, light, dark))
    });
    let user_mode = str_of(appearance, "mode").filter(|mode| MODES.contains(mode));
    let theme_mode = row.as_ref().map(|(row, ..)| {
        str_of(row, "defaultMode")
            .filter(|mode| MODES.contains(mode))
            .unwrap_or("system")
    });
    let mode = user_mode.or(theme_mode).unwrap_or("system");
    let resolved = match mode {
        "system" if appearance.get("prefersDark") == Some(&Value::Bool(true)) => "dark",
        "system" => "light",
        other => other,
    };
    let user_density = str_of(appearance, "density").filter(|d| DENSITIES.contains(d));
    let theme_density = row.as_ref().map(|(row, ..)| {
        str_of(row, "density")
            .filter(|d| DENSITIES.contains(d))
            .unwrap_or(DEFAULT_DENSITY)
    });
    let density = user_density.or(theme_density).unwrap_or(DEFAULT_DENSITY);
    let dark = resolved == "dark";
    let tokens = row.as_ref().map_or(Value::Null, |(_, _, light, dark_map)| {
        if dark {
            dark_map.clone()
        } else {
            light.clone()
        }
    });
    let scale = row
        .as_ref()
        .and_then(|(_, tokens, ..)| scale(tokens.get("scale")))
        .unwrap_or_else(default_scale);
    let palette = row
        .as_ref()
        .and_then(|(_, tokens, ..)| chart(tokens.get("chart")))
        .unwrap_or_else(|| {
            (
                DEFAULTS["chart"]["light"].clone(),
                DEFAULTS["chart"]["dark"].clone(),
            )
        });
    let logo = row
        .as_ref()
        .and_then(|(row, ..)| {
            let logo = row.get("logo")?;
            let light = https_url(&logo["light"])?;
            let shown = if dark {
                https_url(&logo["dark"]).unwrap_or(light)
            } else {
                light
            };
            Some(Value::from(shown))
        })
        .unwrap_or(Value::Null);
    object([
        ("mode", Value::from(mode)),
        ("resolved", Value::from(resolved)),
        ("density", Value::from(density)),
        ("tokens", tokens),
        ("scale", scale),
        ("chart", if dark { palette.1 } else { palette.0 }),
        ("logo", logo),
    ])
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn map(seed: &str) -> Value {
        Value::Object(
            COLOR_TOKENS
                .iter()
                .map(|token| ((*token).to_owned(), Value::from(seed)))
                .collect(),
        )
    }

    fn row() -> Value {
        json!({"theme": {"type": "ui-themes", "id": "t", "attributes": {
            "name": "Ocean", "density": "comfortable", "defaultMode": "dark", "logo": {"light": "https://cdn.example.com/l.svg"},
            "tokens": {"light": map("#ffffff"), "dark": map("#000000")}}}})
    }

    #[test]
    fn no_theme_is_the_built_in_look_and_the_default_scale() {
        let look = resolve(&json!({}), None);
        assert_eq!(look["mode"], "system");
        assert_eq!(look["resolved"], "light");
        assert_eq!(look["density"], "normal", "ops/ui-ledger R20");
        assert_eq!(look["tokens"], Value::Null);
        assert_eq!(look["scale"]["typography"]["size"]["sm"], 13);
        assert_eq!(look["scale"]["spacing"]["unit"], 4);
        assert_eq!(look["chart"][0], "#4f46e5");
        let dark = resolve(&json!({}), Some(&json!({"prefersDark": true})));
        assert_eq!(dark["resolved"], "dark");
        assert_eq!(dark["chart"][0], "#818cf8");
    }

    #[test]
    fn p2_23_order_user_then_theme_then_default() {
        let look = resolve(&row(), None);
        assert_eq!(
            (look["mode"].as_str(), look["resolved"].as_str()),
            (Some("dark"), Some("dark"))
        );
        assert_eq!(look["density"], "comfortable");
        assert_eq!(look["tokens"]["bg"], "#000000");
        assert_eq!(look["logo"], "https://cdn.example.com/l.svg");
        let user = resolve(
            &row(),
            Some(&json!({"mode": "light", "density": "normal", "prefersDark": true})),
        );
        assert_eq!(
            (user["mode"].as_str(), user["resolved"].as_str()),
            (Some("light"), Some("light"))
        );
        assert_eq!(user["density"], "normal");
        assert_eq!(user["tokens"]["bg"], "#ffffff");
        let unknown = resolve(&row(), Some(&json!({"mode": "sepia", "density": "huge"})));
        assert_eq!(unknown["mode"], "dark");
        assert_eq!(unknown["density"], "comfortable");
        let system = resolve(
            &row(),
            Some(&json!({"mode": "system", "prefersDark": false})),
        );
        assert_eq!(system["resolved"], "light");
    }

    #[test]
    fn a_malformed_row_is_no_theme_and_a_malformed_scale_the_default() {
        let mut bad = row();
        bad["theme"]["attributes"]["tokens"]["dark"]["bg"] = json!("#FFFFFF");
        assert_eq!(resolve(&bad, None)["tokens"], Value::Null);
        assert_eq!(resolve(&bad, None)["mode"], "system");
        let mut scaled = row();
        let mut custom = default_scale();
        custom["spacing"]["unit"] = json!(6);
        scaled["theme"]["attributes"]["tokens"]["scale"] = custom.clone();
        assert_eq!(resolve(&scaled, None)["scale"], custom);
        custom["spacing"]["unit"] = json!(9);
        scaled["theme"]["attributes"]["tokens"]["scale"] = custom;
        assert_eq!(resolve(&scaled, None)["scale"], default_scale());
        let mut charted = row();
        let colors: Vec<Value> = (0..8).map(|_| json!("#123456")).collect();
        charted["theme"]["attributes"]["tokens"]["chart"] =
            json!({"light": colors, "dark": colors});
        assert_eq!(resolve(&charted, None)["chart"][7], "#123456");
        charted["theme"]["attributes"]["tokens"]["chart"]["dark"] = json!(["#123456"]);
        assert_eq!(resolve(&charted, None)["chart"][0], "#818cf8");
    }

    #[test]
    fn a_logo_is_https_only_and_dark_falls_back_to_light() {
        let mut themed = row();
        themed["theme"]["attributes"]["logo"] = json!({"light": "http://cdn.example.com/l.svg"});
        assert_eq!(resolve(&themed, None)["logo"], Value::Null);
        themed["theme"]["attributes"]["logo"] = json!({"light": "https://cdn.example.com/l.svg", "dark": "https://cdn.example.com/d.svg"});
        assert_eq!(
            resolve(&themed, None)["logo"],
            "https://cdn.example.com/d.svg"
        );
        let light = resolve(&themed, Some(&json!({"mode": "light"})));
        assert_eq!(light["logo"], "https://cdn.example.com/l.svg");
    }

    /// Kn-dev spec ops/ui-ledger R3: a theme stored before `info` is a theme, and its map gets the
    /// mode's built-in `info`; a malformed `info` is no theme.
    #[test]
    fn a_theme_without_info_draws_the_built_in_info() {
        let mut old = row();
        for mode in ["light", "dark"] {
            old["theme"]["attributes"]["tokens"][mode]
                .as_object_mut()
                .unwrap()
                .remove("info");
        }
        let dark = resolve(&old, None);
        assert_eq!(dark["tokens"]["bg"], "#000000");
        assert_eq!(dark["tokens"]["info"], BUILT_IN["dark"]["info"]);
        let light = resolve(&old, Some(&json!({"mode": "light"})));
        assert_eq!(light["tokens"]["info"], BUILT_IN["light"]["info"]);
        assert_eq!(BUILT_IN["light"]["info"], "#0b5a93");
        let mut bad = row();
        bad["theme"]["attributes"]["tokens"]["dark"]["info"] = json!("blue");
        assert_eq!(resolve(&bad, None)["tokens"], Value::Null);
    }
}
