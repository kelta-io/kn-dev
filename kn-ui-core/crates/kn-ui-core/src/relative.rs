//! The one binder of relative values (kn-dev spec p8/18 R15; kn-protocol
//! `schemas/ui/relative-value.v1`): a tree level's filter (`models/tree_block`), a record list's
//! fixed filters (`models/record_list`) and a list view's conditions (`models/record_list_views`)
//! all bind `{"$user": "id"}`, `{"$user": "orgNode"}` (kn-dev spec p9/13 R5), `{"$today": …}` and
//! `{"$now": …}` here. The grammar and where a
//! token may stand are core-views' (`core_views::relative`), shared with kn-core's checks.
//! `@kn/blocks`' `relative.ts` mirrors it; kn-protocol `ui/conformance/relative-value/binding.json`
//! runs on both.

use core_views::relative::{self, Duration, FieldKind, Token};
use jiff::civil::Date;
use jiff::tz::TimeZone;
use jiff::{Timestamp, Zoned};
use serde_json::Value;

/// Who a read binds its `$user` tokens for: the principal's `id` and its binding node `orgNode`
/// (the manifest's `principal`, kn-protocol `render-fixture.v1`; kn-dev spec p9/13 R5).
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Who<'a> {
    /// The signed-in user's id.
    pub(crate) user: Option<&'a str>,
    /// The caller's binding node.
    pub(crate) org_node: Option<&'a str>,
}

impl<'a> Who<'a> {
    /// The manifest's `principal` (`id`, `orgNode`); an empty string is none.
    pub(crate) fn of(manifest: &'a Value) -> Self {
        let principal = manifest.get("principal");
        let text = |key: &str| {
            principal
                .and_then(|principal| principal.get(key))
                .and_then(Value::as_str)
                .filter(|text| !text.is_empty())
        };
        Self {
            user: text("id"),
            org_node: text("orgNode"),
        }
    }
}

/// What a token binds to.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum Bound {
    /// The operand the read sends.
    Value(String),
    /// The read returns nothing: a token that needs a user (or a binding node), with none.
    Nothing,
    /// The token cannot be bound: malformed, or on a field R11 refuses it.
    Invalid,
}

/// Whether `value` is meant as a relative value: an object with a `$` member that is a token's
/// tag. Anything else is the caller's literal (or a binding a view already resolved).
pub(crate) fn is_tagged(value: &Value) -> bool {
    relative::is_tagged(value)
}

/// The kind of the field `name` of `collection`: `id` is the collection's own id (kn-dev spec p9/13
/// R5: judged, never untyped), any other its served definition field's kind.
pub(crate) fn kind_named(collection: &str, name: &str, field: Option<&Value>) -> FieldKind {
    if name == "id" {
        return FieldKind::id_of(collection);
    }
    field.map_or(FieldKind::Other, kind_of)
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

/// Days since 1970-01-01 of a proleptic Gregorian date (H. Hinnant's `days_from_civil`).
fn epoch_day(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let year_of_era = year - era * 400;
    let day_of_year = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

/// The date `days` after 1970-01-01 (`civil_from_days`).
fn civil(days: i64) -> Option<Date> {
    let days = days + 719_468;
    let era = days.div_euclid(146_097);
    let day_of_era = days - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * shifted + 2) / 5 + 1;
    let month = if shifted < 10 {
        shifted + 3
    } else {
        shifted - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    Date::new(
        i16::try_from(year).ok()?,
        i8::try_from(month).ok()?,
        i8::try_from(day).ok()?,
    )
    .ok()
}

/// `date` moved by the duration's calendar part as jiff's span arithmetic moves it: years and
/// months first, the day clamped to the month's last, then weeks and days. Plain day arithmetic
/// rather than `Span`, which costs the view app's WASM budget (kn-dev spec p8/08 R7) for nothing.
fn moved(date: Date, duration: &Duration) -> Option<Date> {
    let months = i64::from(date.year()) * 12 + i64::from(date.month()) - 1
        + duration.signed(duration.years) * 12
        + duration.signed(duration.months);
    let year = months.div_euclid(12);
    let month = months.rem_euclid(12) + 1;
    let first = Date::new(i16::try_from(year).ok()?, i8::try_from(month).ok()?, 1).ok()?;
    let day = i64::from(date.day().min(first.days_in_month()));
    let days = duration.signed(duration.weeks) * 7 + duration.signed(duration.days);
    civil(epoch_day(year, month, day) + days)
}

/// Whether the duration moves the calendar at all.
fn has_calendar_part(duration: &Duration) -> bool {
    duration.years != 0 || duration.months != 0 || duration.weeks != 0 || duration.days != 0
}

/// The instant `at` (`here` in `zone`) moved by `duration`: the calendar part moves the wall
/// clock in the zone (compatible on a gap or a fold), then the time part moves the instant, as
/// jiff's `Zoned` arithmetic does.
fn now_moved(at: Timestamp, here: &Zoned, zone: &TimeZone, duration: &Duration) -> Option<String> {
    let start = if has_calendar_part(duration) {
        let date = moved(here.date(), duration)?;
        date.to_datetime(here.time())
            .to_zoned(zone.clone())
            .ok()?
            .timestamp()
    } else {
        at
    };
    let seconds = duration.signed(duration.hours) * 3600
        + duration.signed(duration.minutes) * 60
        + duration.signed(duration.seconds);
    instant(&Timestamp::from_second(start.as_second() + seconds).ok()?)
}

/// An instant as RFC 3339 UTC in whole seconds.
fn instant(at: &Timestamp) -> Option<String> {
    Timestamp::from_second(at.as_second())
        .ok()
        .map(|at| at.to_string())
}

/// `value` bound for a field of `kind`, at `now` (RFC 3339), for a user in `zone` (an IANA name;
/// an unknown one is UTC) who is `who`.
pub(crate) fn bind(value: &Value, kind: FieldKind, now: &str, zone: &str, who: Who<'_>) -> Bound {
    // R11's field rule; the operator is the read's, already checked where it was saved.
    if relative::problem(value, kind, "eq").is_some() {
        return Bound::Invalid;
    }
    let Ok(token) = relative::parse(value) else {
        return Bound::Invalid;
    };
    let principal = match token {
        Token::User => Some(who.user),
        Token::OrgNode => Some(who.org_node),
        _ => None,
    };
    if let Some(id) = principal {
        return match id.filter(|id| !id.is_empty()) {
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
        Token::Today(duration) => moved(here.date(), &duration).and_then(|date| match kind {
            FieldKind::Date => Some(date.to_string()),
            _ => date
                .to_zoned(zone)
                .ok()
                .and_then(|start| instant(&start.timestamp())),
        }),
        Token::Now(duration) => now_moved(at, &here, &zone, &duration),
        Token::User | Token::OrgNode => None,
    };
    bound.map_or(Bound::Invalid, Bound::Value)
}

/// Every token in `filters` (`{field, op, value}`, the route's values already in) bound: a
/// field's kind from `kind`, the operator from the filter. `Err(Bound::Nothing)` when one needs a
/// user (or a binding node) and there is none, `Err(Bound::Invalid)` when one cannot be bound. A
/// literal stays.
pub(crate) fn bind_filters(
    filters: Vec<Value>,
    kind: impl Fn(&str) -> FieldKind,
    now: &str,
    zone: &str,
    who: Who<'_>,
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
            match bind(value, field_kind, now, zone, who) {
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

    use super::{Bound, Who, bind, bind_filters};

    /// The conformance files' field names (kn-protocol `ui/conformance/relative-value/`).
    fn kind_named(field: Option<&str>) -> FieldKind {
        match field {
            Some("DATE") => FieldKind::Date,
            Some("DATETIME") => FieldKind::DateTime,
            Some("USER") => FieldKind::UserLookup,
            Some("ORG_NODE") => FieldKind::OrgNodeLookup,
            Some("ORG_NODE_ID") => FieldKind::id_of("org-nodes"),
            Some("ID") => FieldKind::id_of("accounts"),
            _ => FieldKind::Other,
        }
    }

    fn user(id: &str) -> Who<'_> {
        Who {
            user: Some(id),
            org_node: None,
        }
    }

    /// kn-protocol `ui/conformance/relative-value/binding.json` (kn-dev spec p8/18 R15).
    #[test]
    fn binding_conformance() {
        let text =
            include_str!("../../../../kn-protocol/ui/conformance/relative-value/binding.json");
        let file: Value = serde_json::from_str(text).expect("binding.json parses");
        for case in file["cases"].as_array().expect("cases") {
            let found = bind(
                &case["value"],
                kind_named(case["field"].as_str()),
                case["now"].as_str().unwrap_or_default(),
                case["timeZone"].as_str().unwrap_or_default(),
                Who {
                    user: case["userId"].as_str(),
                    org_node: case["orgNodeId"].as_str(),
                },
            );
            let expected = match &case["expect"] {
                Value::String(text) => Bound::Value(text.clone()),
                other if other.get("nothing").is_some() => Bound::Nothing,
                _ => Bound::Invalid,
            };
            assert_eq!(found, expected, "{}", case["name"]);
        }
    }

    /// The day arithmetic agrees with jiff's `Span` arithmetic, which it replaces to keep the
    /// WASM small: every day of 2023 to 2028 (leap days, month ends) under calendar steps, and
    /// `$now` across Berlin's and New York's DST changes.
    #[test]
    fn day_arithmetic_matches_jiffs_spans() {
        use core_views::relative::Duration;
        use jiff::civil::Date;
        use jiff::{Span, Timestamp};

        let step = |negative, years, months, weeks, days, hours, minutes, seconds| Duration {
            negative,
            years,
            months,
            weeks,
            days,
            hours,
            minutes,
            seconds,
        };
        let steps = [
            step(false, 0, 0, 0, 0, 0, 0, 0),
            step(false, 0, 1, 0, 0, 0, 0, 0),
            step(true, 0, 1, 0, 0, 0, 0, 0),
            step(false, 1, 0, 0, 0, 0, 0, 0),
            step(true, 4, 0, 0, 0, 0, 0, 0),
            step(false, 0, 13, 2, 3, 0, 0, 0),
            step(true, 0, 0, 0, 400, 0, 0, 0),
            step(false, 100, 0, 0, 0, 0, 0, 0),
            step(true, 0, 0, 0, 1, 12, 0, 0),
            step(false, 0, 0, 1, 0, 6, 30, 15),
        ];
        let span = |d: &Duration| {
            Span::new()
                .years(d.signed(d.years))
                .months(d.signed(d.months))
                .weeks(d.signed(d.weeks))
                .days(d.signed(d.days))
                .hours(d.signed(d.hours))
                .minutes(d.signed(d.minutes))
                .seconds(d.signed(d.seconds))
        };
        let mut date = Date::constant(2023, 1, 1);
        while date < Date::constant(2029, 1, 1) {
            for d in &steps {
                let calendar = Duration {
                    hours: 0,
                    minutes: 0,
                    seconds: 0,
                    ..*d
                };
                assert_eq!(
                    super::moved(date, &calendar),
                    date.checked_add(span(&calendar)).ok(),
                    "{date} {d:?}"
                );
            }
            date = date.tomorrow().expect("a next day");
        }
        for zone in ["Europe/Berlin", "America/New_York", "UTC"] {
            let mut at: Timestamp = "2026-03-07T00:00:00Z".parse().expect("an instant");
            let end: Timestamp = "2026-11-03T00:00:00Z".parse().expect("an instant");
            let tz = crate::daterange::time_zone(zone).expect("a zone");
            while at < end {
                for d in &steps {
                    let expected = at
                        .to_zoned(tz.clone())
                        .checked_add(span(d))
                        .ok()
                        .and_then(|moved| super::instant(&moved.timestamp()));
                    let found = super::now_moved(at, &at.to_zoned(tz.clone()), &tz, d);
                    assert_eq!(found, expected, "{at} {zone} {d:?}");
                }
                at = Timestamp::from_second(at.as_second() + 1800).expect("an instant");
            }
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
        let bound = bind_filters(filters(), kind, now, "UTC", user("u7")).expect("bound");
        assert_eq!(bound[0]["value"], "open");
        assert_eq!(bound[1]["value"], "2027-02-28");
        assert_eq!(bound[2]["value"], "u7");
        assert_eq!(
            bind_filters(filters(), kind, now, "UTC", Who::default()),
            Err(Bound::Nothing)
        );
        let wrong = vec![serde_json::json!({"field": "rep", "op": "gt", "value": {"$user": "id"}})];
        assert_eq!(
            bind_filters(wrong, kind, now, "UTC", user("u7")),
            Err(Bound::Invalid)
        );
        let wrong =
            vec![serde_json::json!({"field": "status", "op": "eq", "value": {"$today": "P0D"}})];
        assert_eq!(
            bind_filters(wrong, kind, now, "UTC", user("u7")),
            Err(Bound::Invalid)
        );
    }
}
