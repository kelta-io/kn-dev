//! Value checks (write check 6, spec p1/04 → Value contract): the size limit, the definition's
//! schema, then the check its schema names in the `x-kn-check` annotation. A check is data in
//! the definition; this module is the mechanism. The checks:
//!
//! - `"tier-code"`: a string that names a `tier` row (trimmed, any case). Code `enum`.
//! - `"time-zone"`: an IANA time zone name. Code `format`.
//! - `"log-filter"`: a `tracing` EnvFilter directive list. Code `format`.
//! - `{"name": "window-of", "sibling": "<last segment>", "atLeast": <n>}`: an integer at most the
//!   effective value of the sibling key (the key with its last segment replaced), and at least
//!   `atLeast`, or the sibling's value when that is smaller. Codes `maxValue`, `minValue`.

use kn_settings::{Definition, View};
use serde_json::Value;

use crate::schema::{self, CHECK_ANNOTATION, Violation};

/// The check names [`check_annotation`] accepts.
pub const CHECKS: [&str; 4] = ["tier-code", "time-zone", "log-filter", "window-of"];

/// What a value check reads besides the value.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// `settings.value-max-bytes`.
    pub max_bytes: u64,
    /// `metadata.validation.regex-backtrack-limit`.
    pub backtrack_limit: usize,
}

/// The settings that bound value checks.
pub const VALUE_MAX_BYTES_KEY: &str = "settings.value-max-bytes";
/// The backtrack limit of `pattern` checks.
pub const BACKTRACK_LIMIT_KEY: &str = "metadata.validation.regex-backtrack-limit";

impl Limits {
    /// The limits in effect now (platform values, else defaults).
    pub fn of(view: &View) -> Self {
        Self {
            max_bytes: view.u64_or(VALUE_MAX_BYTES_KEY, 65_536),
            backtrack_limit: usize::try_from(view.u64_or(BACKTRACK_LIMIT_KEY, 1_000_000)).unwrap_or(usize::MAX),
        }
    }
}

/// The problem of `schema`'s `x-kn-check`, if any (definition check 2).
pub fn check_annotation(schema: &Value) -> Option<String> {
    let annotation = schema.get(CHECK_ANNOTATION)?;
    match annotation {
        Value::String(name) if CHECKS.contains(&name.as_str()) && name != "window-of" => None,
        Value::Object(o) if o.get("name").and_then(Value::as_str) == Some("window-of") => {
            let sibling_ok = o.get("sibling").and_then(Value::as_str).is_some_and(|s| !s.is_empty());
            let floor_ok = o.get("atLeast").is_none_or(|v| v.as_u64().is_some());
            (!(sibling_ok && floor_ok)).then(|| "window-of needs a sibling and an integer atLeast".to_owned())
        }
        _ => Some(format!("must name one of {}", CHECKS.join(", "))),
    }
}

/// Every problem of `value` for `definition`: the size first (alone when it fails), then every
/// failing schema keyword, then the annotated check when the schema passed. `view` is the
/// context the check reads (the tier list, a sibling's value).
pub fn check(definition: &Definition, value: &Value, view: &View, limits: Limits) -> Vec<Violation> {
    let size = serde_json::to_vec(value).map(|b| b.len() as u64).unwrap_or(u64::MAX);
    if size > limits.max_bytes {
        return vec![Violation::new(
            "",
            "maxBytes",
            format!("is {size} bytes; at most {} are allowed", limits.max_bytes),
        )];
    }
    let mut violations = schema::validate(&definition.schema, value, limits.backtrack_limit);
    if violations.is_empty()
        && let Some(violation) = annotated(definition, value, view)
    {
        violations.push(violation);
    }
    violations
}

fn annotated(definition: &Definition, value: &Value, view: &View) -> Option<Violation> {
    match definition.schema.get(CHECK_ANNOTATION)? {
        Value::String(name) => match name.as_str() {
            "tier-code" => {
                let code = value.as_str()?;
                view.registry()
                    .tier(code)
                    .is_none()
                    .then(|| Violation::new("", "enum", format!("{code} names no tier")))
            }
            "time-zone" => {
                let zone = value.as_str()?;
                jiff::tz::TimeZone::get(zone)
                    .is_err()
                    .then(|| Violation::new("", "format", format!("{zone} is not an IANA time zone")))
            }
            "log-filter" => {
                let filter = value.as_str()?;
                tracing_subscriber::EnvFilter::builder()
                    .parse(filter)
                    .err()
                    .map(|e| Violation::new("", "format", format!("not a log filter: {e}")))
            }
            _ => None,
        },
        Value::Object(o) => {
            let sibling_segment = o.get("sibling")?.as_str()?;
            let floor = o.get("atLeast").and_then(Value::as_u64).unwrap_or(0);
            let (prefix, _) = definition.key.rsplit_once('.')?;
            let sibling_key = format!("{prefix}.{sibling_segment}");
            let sibling = view.effective(&sibling_key).ok()?.value.as_u64()?;
            let v = value.as_u64()?;
            if v > sibling {
                Some(Violation::new(
                    "",
                    "maxValue",
                    format!("must be at most {sibling_key} ({sibling})"),
                ))
            } else if v < floor.min(sibling) {
                Some(Violation::new(
                    "",
                    "minValue",
                    format!("must be at least {}", floor.min(sibling)),
                ))
            } else {
                None
            }
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::sync::Arc;

    use kn_settings::{Exposure, Layers, PlatformValue, Registry, Scope, Tier};
    use serde_json::json;
    use uuid::Uuid;

    use super::*;

    fn definition(key: &str, schema: Value, default: Value) -> Definition {
        Definition {
            key: key.into(),
            label: key.into(),
            description: String::new(),
            category: "test".into(),
            schema,
            default,
            allowed_scopes: vec![Scope::Platform],
            exposure: Exposure::Platform,
            write_permission: kn_settings::DEFAULT_WRITE_PERMISSION.into(),
            user_editable: false,
            protected: false,
            owner: "core".into(),
        }
    }

    fn view(definitions: Vec<Definition>, values: Vec<(&str, Value)>) -> View {
        let registry = Registry::from_layers(Layers {
            definitions,
            tiers: vec![Tier {
                id: Uuid::now_v7(),
                code: "PROFESSIONAL".into(),
                label: "Professional".into(),
            }],
            values: values
                .into_iter()
                .map(|(key, value)| PlatformValue {
                    scope: Scope::Platform,
                    tier_id: None,
                    key: key.into(),
                    value,
                })
                .collect(),
            tenant: None,
        });
        View::new(Arc::new(registry), None)
    }

    const LIMITS: Limits = Limits {
        max_bytes: 64,
        backtrack_limit: 1_000_000,
    };

    fn codes(d: &Definition, value: Value, v: &View) -> Vec<&'static str> {
        check(d, &value, v, LIMITS).into_iter().map(|v| v.code).collect()
    }

    #[test]
    fn size_comes_first_and_alone() {
        let d = definition("t.s", json!({"type": "integer"}), json!(1));
        let v = view(vec![d.clone()], vec![]);
        assert_eq!(codes(&d, json!("x".repeat(100)), &v), ["maxBytes"]);
    }

    #[test]
    fn tier_code_names_a_tier() {
        let d = definition(
            "t.tier",
            json!({"type": "string", "x-kn-check": "tier-code"}),
            json!("PROFESSIONAL"),
        );
        let v = view(vec![d.clone()], vec![]);
        assert!(codes(&d, json!("professional"), &v).is_empty());
        assert_eq!(codes(&d, json!("GOLD"), &v), ["enum"]);
    }

    #[test]
    fn time_zone_and_log_filter() {
        let tz = definition(
            "t.zone",
            json!({"type": "string", "x-kn-check": "time-zone"}),
            json!("UTC"),
        );
        let lf = definition(
            "t.filter",
            json!({"type": "string", "x-kn-check": "log-filter"}),
            json!("info"),
        );
        let v = view(vec![tz.clone(), lf.clone()], vec![]);
        assert!(codes(&tz, json!("Europe/Amsterdam"), &v).is_empty());
        assert_eq!(codes(&tz, json!("Mars/Olympus"), &v), ["format"]);
        assert!(codes(&lf, json!("info,kn_core=debug"), &v).is_empty());
        assert_eq!(codes(&lf, json!("kn_core=[nope"), &v), ["format"]);
    }

    #[test]
    fn window_of_its_sibling() {
        let age = definition("events.stream.s.max-age-ms", json!({"type": "integer"}), json!(300_000));
        let window = definition(
            "events.stream.s.duplicate-window-ms",
            json!({"type": "integer", "x-kn-check": {"name": "window-of", "sibling": "max-age-ms", "atLeast": 120_000}}),
            json!(120_000),
        );
        let v = view(vec![age.clone(), window.clone()], vec![]);
        assert!(codes(&window, json!(120_000), &v).is_empty());
        assert_eq!(codes(&window, json!(60_000), &v), ["minValue"]);
        assert_eq!(codes(&window, json!(400_000), &v), ["maxValue"]);
        let short = view(
            vec![age, window.clone()],
            vec![("events.stream.s.max-age-ms", json!(60_000))],
        );
        assert!(
            codes(&window, json!(60_000), &short).is_empty(),
            "the max age when shorter"
        );
    }
}
