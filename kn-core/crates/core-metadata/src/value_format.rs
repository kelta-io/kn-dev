//! A value format's member check (kn-dev spec p8/14 R14, R16): `core_views::value_format`, the one
//! check kn-core runs on a field's `display.format`, a list view's `columnDisplay`, a metric's
//! `format` and every view prop marked `x-kn-value-format`.

pub use core_views::value_format::{FORMAT_MISMATCH, Problem, is_unit, problems};

#[cfg(test)]
mod tests {
    use serde_json::json;

    use crate::value_display::format_problems;

    /// R16: a member on a kind it does not fit, and `minDigits` above `digits`, at their pointers.
    #[test]
    fn member_fits_kind() {
        let at = |format| {
            format_problems("display/format", &format)
                .into_iter()
                .map(|e| (e.field.clone().unwrap_or_default(), e.code().to_owned()))
                .collect::<Vec<_>>()
        };
        let mismatch = |pointer: &str| vec![(pointer.to_owned(), super::FORMAT_MISMATCH.to_owned())];
        assert_eq!(
            at(json!({"kind": "integer", "currencyDisplay": "code"})),
            mismatch("display/format/currencyDisplay")
        );
        assert_eq!(
            at(json!({"kind": "percent", "digits": 1, "minDigits": 2})),
            mismatch("display/format/minDigits")
        );
        assert_eq!(
            at(json!({"kind": "currency", "dateForm": "full"})),
            mismatch("display/format/dateForm")
        );
        assert_eq!(
            at(json!({"kind": "unit", "unit": "furlong"})),
            mismatch("display/format/unit")
        );
        assert!(at(json!({"kind": "unit", "unit": "kilogram", "unitDisplay": "short"})).is_empty());
        assert!(
            at(json!({"kind": "currency", "currency": "EUR", "accounting": true, "notation": "compact"})).is_empty()
        );
    }
}
