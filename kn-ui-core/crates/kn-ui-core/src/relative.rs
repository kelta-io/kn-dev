//! The one binder of relative values (kn-dev spec p8/18 R15; kn-protocol
//! `schemas/ui/relative-value.v1`): a tree level's filter (`models/tree_block`), a record list's
//! fixed filters (`models/record_list`) and a list view's conditions (`models/record_list_views`)
//! all bind `{"$user": "id"}`, `{"$today": …}` and `{"$now": …}` here. The grammar and where a
//! token may stand are core-views' (`core_views::relative`), shared with kn-core's checks.
//! `@kn/blocks`' `relative.ts` mirrors it; kn-protocol `ui/conformance/relative-value/binding.json`
//! runs on both.

use core_views::relative::{self, Duration, FieldKind, Token};
use jiff::tz::TimeZone;
use jiff::{Span, Timestamp, Zoned};
use serde_json::Value;

/// What a token binds to.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum Bound {
    /// The operand the read sends.
    Value(String),
    /// The read returns nothing: a token that needs a user, with no one signed in.
    Nothing,
    /// The token cannot be bound: malformed, or on a field R11 refuses it.
    Invalid,
}

/// Whether `value` is meant as a relative value: an object with a `$` member that is a token's
/// tag. Anything else is the caller's literal (or a binding a view already resolved).
pub(crate) fn is_tagged(value: &Value) -> bool {
    relative::is_tagged(value)
}

/// The kind of a served collection-definition field (`type`, `reference.target`).
pub(crate) fn kind_of(field: &Value) -> FieldKind {
    let type_key = field
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_ascii_uppercase();
    let target = field
        .get("reference")
        .and_then(|reference| reference.get("target"))
        .and_then(Value::as_str);
    FieldKind::of(&type_key, target)
}

fn span(duration: &Duration) -> Option<Span> {
    Span::new()
        .try_years(duration.signed(duration.years))
        .ok()?
        .try_months(duration.signed(duration.months))
        .ok()?
        .try_weeks(duration.signed(duration.weeks))
        .ok()?
        .try_days(duration.signed(duration.days))
        .ok()?
        .try_hours(duration.signed(duration.hours))
        .ok()?
        .try_minutes(duration.signed(duration.minutes))
        .ok()?
        .try_seconds(duration.signed(duration.seconds))
        .ok()
}

/// An instant as RFC 3339 UTC in whole seconds.
fn instant(at: &Timestamp) -> Option<String> {
    Timestamp::from_second(at.as_second())
        .ok()
        .map(|at| at.to_string())
}

/// `value` bound for a field of `kind`, at `now` (RFC 3339), for a user in `zone` (an IANA name;
/// an unknown one is UTC) whose id is `user`.
pub(crate) fn bind(
    value: &Value,
    kind: FieldKind,
    now: &str,
    zone: &str,
    user: Option<&str>,
) -> Bound {
    // R11's field rule; the operator is the read's, already checked where it was saved.
    if relative::problem(value, kind, "eq").is_some() {
        return Bound::Invalid;
    }
    let Ok(token) = relative::parse(value) else {
        return Bound::Invalid;
    };
    if token == Token::User {
        return match user.filter(|id| !id.is_empty()) {
            Some(id) => Bound::Value(id.to_owned()),
            None => Bound::Nothing,
        };
    }
    let zone = crate::daterange::time_zone(zone).unwrap_or(TimeZone::UTC);
    let Ok(at) = now.parse::<Timestamp>() else {
        return Bound::Invalid;
    };
    let here: Zoned = at.to_zoned(zone.clone());
    let bound = match token {
        Token::Today(duration) => span(&duration)
            .and_then(|step| here.date().checked_add(step).ok())
            .and_then(|date| match kind {
                FieldKind::Date => Some(date.to_string()),
                _ => date
                    .to_zoned(zone)
                    .ok()
                    .and_then(|start| instant(&start.timestamp())),
            }),
        Token::Now(duration) => span(&duration)
            .and_then(|step| here.checked_add(step).ok())
            .and_then(|moved| instant(&moved.timestamp())),
        Token::User => None,
    };
    bound.map_or(Bound::Invalid, Bound::Value)
}

/// Every token in `filters` (`{field, op, value}`, the route's values already in) bound: a
/// field's kind from `kind`, the operator from the filter. `Err(Bound::Nothing)` when one needs a
/// user and nobody is signed in, `Err(Bound::Invalid)` when one cannot be bound. A literal stays.
pub(crate) fn bind_filters(
    filters: Vec<Value>,
    kind: impl Fn(&str) -> FieldKind,
    now: &str,
    zone: &str,
    user: Option<&str>,
) -> Result<Vec<Value>, Bound> {
    filters
        .into_iter()
        .map(|mut filter| {
            let Some(value) = filter.get("value").filter(|value| is_tagged(value)) else {
                return Ok(filter);
            };
            let field_kind = kind(
                filter
                    .get("field")
                    .and_then(Value::as_str)
                    .unwrap_or_default(),
            );
            let op = filter.get("op").and_then(Value::as_str).unwrap_or_default();
            if relative::problem(value, field_kind, op).is_some() {
                return Err(Bound::Invalid);
            }
            match bind(value, field_kind, now, zone, user) {
                Bound::Value(text) => {
                    if let Some(map) = filter.as_object_mut() {
                        map.insert("value".into(), Value::from(text));
                    }
                    Ok(filter)
                }
                other => Err(other),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use core_views::relative::FieldKind;
    use serde_json::Value;

    use super::{Bound, bind, bind_filters};

    /// kn-protocol `ui/conformance/relative-value/binding.json` (kn-dev spec p8/18 R15).
    #[test]
    fn binding_conformance() {
        let text =
            include_str!("../../../../kn-protocol/ui/conformance/relative-value/binding.json");
        let file: Value = serde_json::from_str(text).expect("binding.json parses");
        for case in file["cases"].as_array().expect("cases") {
            let kind = match case["field"].as_str() {
                Some("DATE") => FieldKind::Date,
                Some("DATETIME") => FieldKind::DateTime,
                Some("USER") => FieldKind::UserLookup,
                _ => FieldKind::Other,
            };
            let found = bind(
                &case["value"],
                kind,
                case["now"].as_str().unwrap_or_default(),
                case["timeZone"].as_str().unwrap_or_default(),
                case["userId"].as_str(),
            );
            let expected = match &case["expect"] {
                Value::String(text) => Bound::Value(text.clone()),
                other if other.get("nothing").is_some() => Bound::Nothing,
                _ => Bound::Invalid,
            };
            assert_eq!(found, expected, "{}", case["name"]);
        }
    }

    /// A record list's fixed filters (R14): every token bound by its field's kind and the
    /// filter's operator; a literal stays; no user is `Nothing`; a wrong field is `Invalid`.
    #[test]
    fn fixed_filters_bind_by_kind_and_operator() {
        let kind = |name: &str| match name {
            "closesOn" => FieldKind::Date,
            "rep" => FieldKind::UserLookup,
            _ => FieldKind::Other,
        };
        let filters = || {
            vec![
                serde_json::json!({"field": "status", "op": "eq", "value": "open"}),
                serde_json::json!({"field": "closesOn", "op": "lt", "value": {"$today": "P1M"}}),
                serde_json::json!({"field": "rep", "op": "eq", "value": {"$user": "id"}}),
            ]
        };
        let now = "2027-01-31T10:00:00Z";
        let bound = bind_filters(filters(), kind, now, "UTC", Some("u7")).expect("bound");
        assert_eq!(bound[0]["value"], "open");
        assert_eq!(bound[1]["value"], "2027-02-28");
        assert_eq!(bound[2]["value"], "u7");
        assert_eq!(
            bind_filters(filters(), kind, now, "UTC", None),
            Err(Bound::Nothing)
        );
        let wrong = vec![serde_json::json!({"field": "rep", "op": "gt", "value": {"$user": "id"}})];
        assert_eq!(
            bind_filters(wrong, kind, now, "UTC", Some("u7")),
            Err(Bound::Invalid)
        );
        let wrong =
            vec![serde_json::json!({"field": "status", "op": "eq", "value": {"$today": "P0D"}})];
        assert_eq!(
            bind_filters(wrong, kind, now, "UTC", Some("u7")),
            Err(Bound::Invalid)
        );
    }
}
