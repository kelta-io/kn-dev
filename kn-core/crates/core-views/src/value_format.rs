//! The member check of a value format (kn-dev spec p8/14 R14, R16): kn-protocol
//! `ui/value-format.v1`'s schema says each member's own shape; this says which kinds each member
//! fits, that `minDigits` is at most `digits`, and that a `unit` names a unit of its kind (a
//! duration's `ms`, `s`, `min` or `h`; a simple unit of kn-protocol `ui/units.json`). kn-core runs
//! it wherever a format is stored (a field's `display`, a list view's `columnDisplay`, a metric's
//! `format`) and the view check runs it on every prop marked `x-kn-value-format`.

use std::sync::LazyLock;

use serde_json::Value;

/// The field error code of a member that does not fit (R16).
pub const FORMAT_MISMATCH: &str = "formatMismatch";

/// A duration's units.
const DURATION_UNITS: [&str; 4] = ["ms", "s", "min", "h"];

/// ECMA-402's sanctioned simple units, sorted.
static UNITS: LazyLock<Vec<&'static str>> = LazyLock::new(|| {
    let mut units: Vec<&'static str> = include_str!(concat!(env!("OUT_DIR"), "/units.txt"))
        .split('\n')
        .filter(|unit| !unit.is_empty())
        .collect();
    units.sort_unstable();
    units
});

/// Whether `unit` is one of kn-protocol `ui/units.json`'s simple units.
pub fn is_unit(unit: &str) -> bool {
    UNITS.binary_search(&unit).is_ok()
}

/// The kinds each optional member fits. `unit` is judged by kind (below), `kind` is the schema's.
const FITS: [(&str, &[&str]); 14] = [
    ("currency", &["currency"]),
    (
        "digits",
        &["number", "percent", "currency", "unit", "bytes", "duration"],
    ),
    ("minDigits", &["number", "currency", "percent", "unit"]),
    ("notation", &["number", "integer", "currency"]),
    ("grouping", &["number", "integer", "currency", "percent", "unit"]),
    ("signDisplay", &["number", "integer", "currency", "percent", "unit"]),
    ("currencyDisplay", &["currency"]),
    ("accounting", &["currency"]),
    ("scale", &["percent"]),
    ("unitDisplay", &["unit"]),
    ("dateForm", &["datetime", "date"]),
    ("time", &["datetime"]),
    ("age", &["datetime", "date"]),
    ("unit", &["duration", "unit"]),
];

/// One member that does not fit: its pointer relative to the format (`/minDigits`) and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    /// The member's pointer under the format, `""` for the format itself.
    pub pointer: String,
    /// A fixed sentence naming the rule.
    pub detail: &'static str,
}

fn problem(member: &str, detail: &'static str) -> Problem {
    Problem {
        pointer: if member.is_empty() {
            String::new()
        } else {
            format!("/{member}")
        },
        detail,
    }
}

/// Every member of `format` that does not fit its kind, in member order. A format that is not an
/// object or has no string `kind` is the schema's to refuse: none here.
pub fn problems(format: &Value) -> Vec<Problem> {
    let Some(members) = format.as_object() else {
        return Vec::new();
    };
    let Some(kind) = members.get("kind").and_then(Value::as_str) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (member, value) in members {
        let Some((_, kinds)) = FITS.iter().find(|(name, _)| name == member) else {
            continue;
        };
        if !kinds.contains(&kind) {
            out.push(problem(member, "The member does not fit the format's kind"));
            continue;
        }
        match member.as_str() {
            "unit" => {
                let unit = value.as_str().unwrap_or_default();
                let fits = if kind == "duration" {
                    DURATION_UNITS.contains(&unit)
                } else {
                    is_unit(unit)
                };
                if !fits {
                    out.push(problem(member, "The unit is not a unit of the format's kind"));
                }
            }
            "minDigits" => {
                let least = value.as_u64();
                let most = members.get("digits").and_then(Value::as_u64);
                if least.zip(most).is_some_and(|(least, most)| least > most) {
                    out.push(problem(member, "minDigits is above digits"));
                }
            }
            "dateForm" if value.as_str() == Some("time") && kind == "date" => {
                out.push(problem(member, "A date has no time form"));
            }
            // The other forms have a time already, or leave the day out (kn-dev spec p8/45 R17).
            "time"
                if value.as_bool() == Some(true)
                    && !matches!(
                        members.get("dateForm").and_then(Value::as_str),
                        None | Some("short" | "medium" | "long" | "full" | "monthDay")
                    ) =>
            {
                out.push(problem(member, "This date form takes no time"));
            }
            _ => {}
        }
    }
    if kind == "unit" && !members.contains_key("unit") {
        out.push(problem("unit", "A unit format names its unit"));
    }
    out
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn pointers(format: Value) -> Vec<String> {
        problems(&format).into_iter().map(|p| p.pointer).collect()
    }

    #[test]
    fn members_fit_their_kinds() {
        assert!(
            pointers(json!({"kind": "currency", "currency": "EUR", "accounting": true, "notation": "compact"}))
                .is_empty()
        );
        assert!(pointers(json!({"kind": "duration", "unit": "s", "digits": 1})).is_empty());
        assert!(pointers(json!({"kind": "unit", "unit": "kilogram", "unitDisplay": "short"})).is_empty());
        assert!(pointers(json!({"kind": "date", "dateForm": "monthDay", "age": false})).is_empty());
        for form in ["short", "medium", "long", "full", "monthDay"] {
            assert!(pointers(json!({"kind": "datetime", "dateForm": form, "time": true})).is_empty());
        }
        assert!(pointers(json!({"kind": "datetime", "time": true})).is_empty());
        for form in ["monthYear", "time"] {
            assert_eq!(
                pointers(json!({"kind": "datetime", "dateForm": form, "time": true})),
                ["/time"]
            );
        }
        assert_eq!(pointers(json!({"kind": "date", "time": true})), ["/time"]);
        assert_eq!(
            pointers(json!({"kind": "integer", "currencyDisplay": "code"})),
            ["/currencyDisplay"]
        );
        assert_eq!(pointers(json!({"kind": "currency", "dateForm": "full"})), ["/dateForm"]);
        assert_eq!(
            pointers(json!({"kind": "percent", "digits": 1, "minDigits": 2})),
            ["/minDigits"]
        );
        assert_eq!(pointers(json!({"kind": "unit", "unit": "furlong"})), ["/unit"]);
        assert_eq!(pointers(json!({"kind": "unit"})), ["/unit"]);
        assert_eq!(pointers(json!({"kind": "duration", "unit": "kilogram"})), ["/unit"]);
        assert_eq!(pointers(json!({"kind": "date", "dateForm": "time"})), ["/dateForm"]);
        assert_eq!(pointers(json!({"kind": "text", "digits": 2})), ["/digits"]);
    }

    #[test]
    fn units_are_the_protocol_list() {
        assert!(is_unit("kilogram") && is_unit("celsius") && !is_unit("furlong"));
    }
}
