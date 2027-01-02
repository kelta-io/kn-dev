//! The rules of `ui-themes` (spec p2/23): every contrast pair, in each mode, reaches its minimum.
//!
//! kn-protocol's `ui-theme-tokens.v1` states the shape (complete light and dark maps of lower-case
//! `#rrggbb` values); this hook checks it, and the logo's `ui-theme-logo.v1`, since a `JSON` field's
//! `schema` documents the value but is not checked by the pipeline. The pairs come from that schema's
//! `x-kn-contrast-pairs` annotation, so kn-core holds no copy of the catalog: a failing pair is
//! one `400` error with `source.pointer` at the foreground token and `meta` naming the pair, the
//! ratio and the minimum (Q2: refused, never warned). A pair with `tint` is a tone on its tint
//! (kn-dev spec ops/ui-ledger R4): its background is the tone mixed that share into `bg`. A pair
//! whose token the map lacks is not checked: `info` is optional (ui-ledger R3), and the schema
//! reports a missing required token.

use std::sync::{Arc, LazyLock};

use core_model::Collection;
use futures::FutureExt as _;
use futures::future::BoxFuture;
use serde_json::{Map, Value, json};

use crate::error::{FieldError, WriteError};
use crate::hooks::{HookContext, HooksBuilder, StoredRead, Trigger, ValidatorHook};
use crate::store::{Record, Tx};

/// The collection.
pub const UI_THEMES: &str = "ui-themes";

/// The hook name in the binding snapshot.
pub const NAME: &str = "ui-theme-rules";

/// The `$id` of the tokens schema.
pub const TOKENS_SCHEMA_ID: &str = "https://schemas.kelta.io/kn-protocol/schemas/ui/ui-theme-tokens.v1.schema.json";

/// The `$id` of the logo schema.
pub const LOGO_SCHEMA_ID: &str = "https://schemas.kelta.io/kn-protocol/schemas/ui/ui-theme-logo.v1.schema.json";

/// The code of a pair below its minimum.
pub const CONTRAST: &str = "contrast";

/// The modes a theme maps, in the order errors are reported.
pub const MODES: [&str; 2] = ["light", "dark"];

/// One pair the catalog draws: `fg` on `bg` must reach `min`.
#[derive(Clone, Debug, PartialEq)]
pub struct Pair {
    /// The foreground token.
    pub fg: String,
    /// The background token.
    pub bg: String,
    /// The WCAG 2.x contrast it must reach.
    pub min: f64,
    /// A tone on its tint: the background is `fg` mixed this percent into `bg`.
    pub tint: Option<f64>,
}

/// The pairs of `ui-theme-tokens.v1`'s `x-kn-contrast-pairs`, read once from the embedded schema.
pub fn pairs() -> &'static [Pair] {
    static PAIRS: LazyLock<Vec<Pair>> = LazyLock::new(|| {
        core_model::protocol::schema(TOKENS_SCHEMA_ID)
            .and_then(|schema| schema.document.get("x-kn-contrast-pairs"))
            .and_then(Value::as_array)
            .map(|pairs| {
                pairs
                    .iter()
                    .filter_map(|pair| {
                        Some(Pair {
                            fg: pair.get("fg")?.as_str()?.to_owned(),
                            bg: pair.get("bg")?.as_str()?.to_owned(),
                            min: pair.get("min")?.as_f64()?,
                            tint: pair.get("tint").and_then(Value::as_f64),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default()
    });
    &PAIRS
}

fn channel(value: u8) -> f64 {
    let c = f64::from(value) / 255.0;
    if c <= 0.039_28 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// The relative luminance of a `#rrggbb` color, or `None` for anything else.
fn luminance(hex: &str) -> Option<f64> {
    let digits = hex.strip_prefix('#')?;
    if digits.len() != 6 || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let part = |i: usize| u8::from_str_radix(&digits[i..i + 2], 16).ok();
    Some(0.2126 * channel(part(0)?) + 0.7152 * channel(part(2)?) + 0.0722 * channel(part(4)?))
}

/// `a` mixed `percent`% into `b`, channel by channel in sRGB, rounded to `#rrggbb` (`@kn/ui`'s
/// `mixColors`, CSS `color-mix(in srgb, a percent%, b)`), or `None` for anything but two colors.
pub fn mix(a: &str, b: &str, percent: f64) -> Option<String> {
    let channels = |hex: &str| -> Option<[f64; 3]> {
        let digits = hex.strip_prefix('#')?;
        if digits.len() != 6 || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let part = |i: usize| u8::from_str_radix(&digits[i..i + 2], 16).ok().map(f64::from);
        Some([part(0)?, part(2)?, part(4)?])
    };
    let (a, b) = (channels(a)?, channels(b)?);
    let mixed: Vec<String> = (0..3)
        .map(|i| {
            // A channel of two bytes stays in 0..=255, so the cast cannot truncate.
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let value = ((a[i] * percent + b[i] * (100.0 - percent)) / 100.0).round() as u8;
            format!("{value:02x}")
        })
        .collect();
    Some(format!("#{}", mixed.concat()))
}

/// The WCAG 2.x contrast ratio of two `#rrggbb` colors (as `@kn/ui`'s `contrastRatio`).
pub fn contrast_ratio(a: &str, b: &str) -> Option<f64> {
    let (a, b) = (luminance(a)?, luminance(b)?);
    let (hi, lo) = if a >= b { (a, b) } else { (b, a) };
    Some((hi + 0.05) / (lo + 0.05))
}

/// The ratio as the error reports it: two decimals, rounded down, so a reported ratio is never
/// above the one that failed.
fn reported(ratio: f64) -> f64 {
    (ratio * 100.0).floor() / 100.0
}

/// One error per pair below its minimum, in each mode of `tokens`. A map or token the schema
/// would refuse is skipped: the field's schema reports it.
pub fn check(tokens: &Value) -> Vec<FieldError> {
    let mut errors = Vec::new();
    for mode in MODES {
        let Some(map) = tokens.get(mode).and_then(Value::as_object) else {
            continue;
        };
        for pair in pairs() {
            let color = |token: &str| map.get(token).and_then(Value::as_str);
            let (Some(fg), Some(bg)) = (color(&pair.fg), color(&pair.bg)) else {
                continue;
            };
            let background = match pair.tint {
                Some(tint) => mix(fg, bg, tint),
                None => Some(bg.to_owned()),
            };
            let Some(ratio) = background.and_then(|bg| contrast_ratio(fg, &bg)) else {
                continue;
            };
            if ratio < pair.min {
                let mut meta = Map::new();
                meta.insert("mode".into(), json!(mode));
                meta.insert("foreground".into(), json!(pair.fg));
                meta.insert("background".into(), json!(pair.bg));
                meta.insert("ratio".into(), json!(reported(ratio)));
                meta.insert("minimum".into(), json!(pair.min));
                let on = match pair.tint {
                    Some(tint) => {
                        meta.insert("tint".into(), json!(tint));
                        format!("its {tint}% tint on {}", pair.bg)
                    }
                    None => pair.bg.clone(),
                };
                errors.push(
                    FieldError::new(
                        &format!("tokens/{mode}/{}", pair.fg),
                        CONTRAST,
                        format!(
                            "{} on {on} in {mode} mode has contrast {:.2}, below {}",
                            pair.fg,
                            reported(ratio),
                            pair.min
                        ),
                    )
                    .with_meta(meta),
                );
            }
        }
    }
    errors
}

/// The chart palette's rule (kn-dev spec p2/43 R34): `x-kn-chart-contrast` of the tokens schema,
/// the background token each colour is judged on and the contrast it must reach.
pub fn chart_contrast() -> Option<(&'static str, f64)> {
    static RULE: LazyLock<Option<(String, f64)>> = LazyLock::new(|| {
        let rule = core_model::protocol::schema(TOKENS_SCHEMA_ID)?
            .document
            .get("x-kn-chart-contrast")?
            .clone();
        Some((rule.get("bg")?.as_str()?.to_owned(), rule.get("min")?.as_f64()?))
    });
    RULE.as_ref().map(|(bg, min)| (bg.as_str(), *min))
}

/// One error per `tokens.chart` colour below the chart contrast against its mode's background
/// token, at `tokens/chart/<mode>/<index>`. An absent palette uses the built-in one: nothing to check.
pub fn check_chart(tokens: &Value) -> Vec<FieldError> {
    let mut errors = Vec::new();
    let (Some(chart), Some((bg_token, min))) = (tokens.get("chart"), chart_contrast()) else {
        return errors;
    };
    for mode in MODES {
        let (Some(colors), Some(bg)) = (
            chart.get(mode).and_then(Value::as_array),
            tokens
                .get(mode)
                .and_then(|map| map.get(bg_token))
                .and_then(Value::as_str),
        ) else {
            continue;
        };
        for (index, color) in colors.iter().enumerate() {
            let Some(ratio) = color.as_str().and_then(|color| contrast_ratio(color, bg)) else {
                continue;
            };
            if ratio < min {
                let mut meta = Map::new();
                meta.insert("mode".into(), json!(mode));
                meta.insert("background".into(), json!(bg_token));
                meta.insert("ratio".into(), json!(reported(ratio)));
                meta.insert("minimum".into(), json!(min));
                errors.push(
                    FieldError::new(
                        &format!("tokens/chart/{mode}/{index}"),
                        CONTRAST,
                        format!(
                            "chart colour {index} on {bg_token} in {mode} mode has contrast {:.2}, below {min}",
                            reported(ratio)
                        ),
                    )
                    .with_meta(meta),
                );
            }
        }
    }
    errors
}

/// One error per failing keyword of `value` against the embedded schema `id` (or one of its
/// fragments, `…#/properties/steps`), at `field`. A missing member is reported at the object that
/// lacks it, naming the member.
pub fn shape(field: &str, id: &str, value: &Value) -> Vec<FieldError> {
    let Some((schema, node)) = core_model::protocol::schema_node(id) else {
        return vec![FieldError::new(field, "schema", format!("{id} is not embedded"))];
    };
    // Every embedded schema, so a cross-document `$ref` resolves (kn-dev spec p6/10: the API
    // operations' parameter schemas name `settings/definition-schema.v1`).
    let resources = core_catalogs::document_schema::Resources::new(
        std::iter::once(&schema.document).chain(core_model::protocol::schemas().iter().map(|s| &s.document)),
    );
    failures(&resources, field, &schema.id, node, value)
}

/// One error per failing keyword of `value` against `node` of the document `base` in `resources`,
/// at `field`, as [`shape`] reports them.
pub(crate) fn failures(
    resources: &core_catalogs::document_schema::Resources,
    field: &str,
    base: &str,
    node: &Value,
    value: &Value,
) -> Vec<FieldError> {
    let mut errors: Vec<FieldError> = Vec::new();
    for failure in core_catalogs::document_schema::validate(resources, base, node, value) {
        let (path, message) = if failure.keyword == "required" {
            let (parent, member) = failure.path.rsplit_once('/').unwrap_or(("", failure.path.as_str()));
            (parent.to_owned(), format!("{member} is required"))
        } else {
            (failure.path.clone(), format!("fails {}", failure.keyword))
        };
        let at = format!("{field}{path}");
        if !errors
            .iter()
            .any(|e| e.field.as_deref() == Some(at.as_str()) && e.code() == failure.keyword)
        {
            errors.push(FieldError::new(&at, &failure.keyword, message));
        }
    }
    errors
}

/// Every problem of a theme row: the shape of `tokens` and `logo`, then, when `tokens` has the
/// right shape, each pair below its minimum.
pub fn problems(record: &Record) -> Vec<FieldError> {
    let null = Value::Null;
    let tokens = record.get("tokens").unwrap_or(&null);
    let mut errors = shape("tokens", TOKENS_SCHEMA_ID, tokens);
    if errors.is_empty() {
        errors.extend(check(tokens));
        errors.extend(check_chart(tokens));
    }
    if let Some(logo) = record.get("logo").filter(|logo| !logo.is_null()) {
        errors.extend(shape("logo", LOGO_SCHEMA_ID, logo));
    }
    errors
}

/// The `ui-themes` validator.
#[derive(Debug, Default)]
pub struct Rules;

impl Rules {
    /// Binds the rules on `ui-themes`.
    pub fn bind(builder: HooksBuilder) -> HooksBuilder {
        builder.validator(UI_THEMES, NAME, Arc::new(Self))
    }
}

impl ValidatorHook for Rules {
    fn validate<'a>(
        &'a self,
        _context: HookContext<'a>,
        _tx: &'a mut Tx<'_, '_>,
        _before: Option<&'a Record>,
        after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
        async move { Ok(problems(after)) }.boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        // `after` holds the stored tokens and logo on an update that does not send them.
        StoredRead::each(&Trigger::AnyUpdate, UI_THEMES, &["logo", "tokens"])
    }
}

#[cfg(test)]
mod tests;
