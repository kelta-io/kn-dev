#![allow(clippy::unwrap_used)]

use jiff::Timestamp;
use jiff::civil::Date;
use jiff::tz::TimeZone;
use serde_json::{Value, json};
use uuid::Uuid;

use super::{Bounds, Calendar, Point, Unit, auto, floor, floor_date, instant_of, next, shift_date, thresholds};
use crate::aggregate::{Limits, groups, parse, select};
use crate::scope::ReadScope;
use crate::sql::{self, Source};
use crate::testing::{gadgets, params};

const VECTORS: &str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/date-range-vectors/resolve.json"));

fn ts(text: &str) -> Timestamp {
    text.parse().unwrap()
}

fn calendar(zone: &str, week_start: i8) -> Calendar {
    Calendar {
        zone: TimeZone::get(zone).unwrap(),
        week_start,
    }
}

/// R2, R30: the date range input's calendar presets and a bucket share one definition. Every
/// calendar case of kn-protocol's `date-range/resolve.json` (the vectors `@kn/blocks` runs) is
/// the bucket that holds `now`, `offset` units back, and the one before it.
#[test]
fn matches_date_range_vectors() {
    let file: Value = serde_json::from_str(VECTORS).unwrap();
    let mut checked = 0;
    for case in file["cases"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let Some(unit) = case["preset"]["calendar"].as_str() else {
            continue;
        };
        // Kn-dev spec p11/01 R18: a half year is a preset's unit, never a bucket's.
        if unit == "half" {
            assert_eq!(Unit::parse(unit), None);
            continue;
        }
        let unit = Unit::parse(unit).unwrap();
        let offset = case["preset"]["offset"].as_i64().unwrap();
        let to_date = case["preset"]["toDate"].as_bool().unwrap_or(false);
        let week_start = i8::try_from(case["weekStart"].as_i64().unwrap()).unwrap();
        let cal = calendar(case["timeZone"].as_str().unwrap(), week_start);
        let now = ts(case["now"].as_str().unwrap());
        let expected = &case["expected"];
        let start = floor(now, unit, &cal.zone, week_start);
        let local = cal.zone.to_datetime(start).date();
        let from = instant_of(
            &cal.zone,
            shift_date(local, unit, offset).to_datetime(jiff::civil::Time::midnight()),
        );
        let previous_from = instant_of(
            &cal.zone,
            shift_date(local, unit, offset - 1).to_datetime(jiff::civil::Time::midnight()),
        );
        let to = if to_date {
            now
        } else {
            next(from, unit, &cal.zone, week_start)
        };
        let previous_to = if to_date {
            let local_now = cal.zone.to_datetime(now);
            instant_of(
                &cal.zone,
                shift_date(local_now.date(), unit, -1).to_datetime(local_now.time()),
            )
        } else {
            from
        };
        if case["granularity"] == "date" {
            let day = |t: Timestamp| cal.zone.to_datetime(t).date().to_string();
            assert_eq!(expected["from"], json!(day(from)), "{name}");
            assert_eq!(expected["previousFrom"], json!(day(previous_from)), "{name}");
        } else {
            assert_eq!(expected["from"], json!(from.to_string()), "{name}: from");
            assert_eq!(expected["to"], json!(to.to_string()), "{name}: to");
            assert_eq!(
                expected["previousFrom"],
                json!(previous_from.to_string()),
                "{name}: previousFrom"
            );
            assert_eq!(
                expected["previousTo"],
                json!(previous_to.to_string()),
                "{name}: previousTo"
            );
        }
        checked += 1;
    }
    assert!(checked >= 10, "the calendar cases ran: {checked}");
}

/// R2: a local start in a DST gap is the first instant after it; a day with a gap has 23 hour
/// buckets and a day with a fold 25.
#[test]
fn dst_gap_start() {
    // Chile moves 00:00 to 01:00 on 6 September 2026: that day starts at 04:00Z.
    let santiago = calendar("America/Santiago", 1);
    assert_eq!(
        floor(ts("2026-09-06T15:00:00Z"), Unit::Day, &santiago.zone, 1),
        ts("2026-09-06T04:00:00Z")
    );
    let berlin = calendar("Europe/Berlin", 1);
    let day = |from: &str, to: &str| Bounds {
        lower: Point::Instant(ts(from)),
        upper: Point::Instant(ts(to)),
        upper_inclusive: false,
    };
    let spring = thresholds(
        &day("2026-03-28T23:00:00Z", "2026-03-29T22:00:00Z"),
        Unit::Hour,
        &berlin,
        1000,
    )
    .unwrap();
    assert_eq!(spring.len() - 1, 23);
    let autumn = thresholds(
        &day("2026-10-24T22:00:00Z", "2026-10-25T23:00:00Z"),
        Unit::Hour,
        &berlin,
        1000,
    )
    .unwrap();
    assert_eq!(autumn.len() - 1, 25);
    // The day after the spring switch starts at 22:00Z (CEST).
    assert_eq!(
        next(ts("2026-03-28T23:00:00Z"), Unit::Day, &berlin.zone, 1),
        ts("2026-03-29T22:00:00Z")
    );
}

/// R2, R8: weeks start on the week start; quarters in January, April, July, October.
#[test]
fn units_floor_on_the_calendar() {
    let wednesday = Date::new(2026, 3, 4).unwrap();
    assert_eq!(floor_date(wednesday, Unit::Week, 1), Date::new(2026, 3, 2).unwrap());
    assert_eq!(floor_date(wednesday, Unit::Week, 7), Date::new(2026, 3, 1).unwrap());
    assert_eq!(floor_date(wednesday, Unit::Week, 3), wednesday);
    assert_eq!(
        floor_date(Date::new(2026, 8, 31).unwrap(), Unit::Quarter, 1),
        Date::new(2026, 7, 1).unwrap()
    );
    let utc = calendar("UTC", 1);
    assert_eq!(
        floor(ts("2026-03-04T10:17:42.5Z"), Unit::Minute, &utc.zone, 1),
        ts("2026-03-04T10:17:00Z")
    );
    // India is UTC+05:30: an hour bucket starts at the local hour.
    let kolkata = calendar("Asia/Kolkata", 1);
    assert_eq!(
        floor(ts("2026-03-04T10:17:00Z"), Unit::Hour, &kolkata.zone, 1),
        ts("2026-03-04T09:30:00Z")
    );
}

/// R6: `auto` climbs the ladder to the first unit with at most the cap.
#[test]
fn auto_climbs_the_ladder() {
    let utc = calendar("UTC", 1);
    let span = |from: &str, to: &str| Bounds {
        lower: Point::Instant(ts(from)),
        upper: Point::Instant(ts(to)),
        upper_inclusive: false,
    };
    assert_eq!(
        auto(&span("2025-01-01T00:00:00Z", "2027-01-01T00:00:00Z"), &utc, 100),
        Unit::Month
    );
    assert_eq!(
        auto(&span("2026-03-01T00:00:00Z", "2026-03-05T00:00:00Z"), &utc, 100),
        Unit::Hour
    );
    assert_eq!(
        auto(&span("2026-03-01T00:00:00Z", "2026-03-01T01:00:00Z"), &utc, 100),
        Unit::Minute
    );
    let dates = Bounds {
        lower: Point::Date(Date::new(2026, 3, 1).unwrap()),
        upper: Point::Date(Date::new(2026, 3, 2).unwrap()),
        upper_inclusive: false,
    };
    assert_eq!(auto(&dates, &utc, 100), Unit::Day);
}

fn bucketed(pairs: &[(&str, &str)]) -> crate::aggregate::AggregateQuery {
    parse(
        &params(pairs),
        &gadgets(),
        &ReadScope::testing_all(),
        Limits::new(200, 3),
    )
    .unwrap()
}

/// A request's extra parameters, the parameter the error names, and its detail.
type Case<'a> = (&'a [(&'a str, &'a str)], &'a str, &'a str);

/// R1–R3: the parameter rules, each naming its parameter.
#[test]
fn bucket_parameter_errors() {
    let range = [
        ("filter[seen][gte]", "2026-03-01T00:00:00Z"),
        ("filter[seen][lt]", "2026-03-04T00:00:00Z"),
    ];
    let cases: &[Case] = &[
        (
            &[("groupBy", "name"), ("timeBucket", "day")],
            "timeBucket",
            "timeBucket needs a date or date-time field first in groupBy",
        ),
        (
            &[("groupBy", "seen"), ("timeBucket", "fortnight")],
            "timeBucket",
            "timeBucket 'fortnight' is not one of minute, hour, day, week, month, quarter, year, auto",
        ),
        (
            &[("groupBy", "born"), ("timeBucket", "hour")],
            "timeBucket",
            "timeBucket 'hour' does not apply to field 'born' of type DATE",
        ),
        (
            &[("groupBy", "seen"), ("timeZone", "UTC")],
            "timeZone",
            "timeZone needs timeBucket",
        ),
        (
            &[("groupBy", "seen"), ("timeBucket", "day"), ("timeZone", "Mars/Olympus")],
            "timeZone",
            "timeZone 'Mars/Olympus' is not a known time zone",
        ),
    ];
    for (pairs, parameter, detail) in cases {
        let mut all = params(pairs);
        all.extend(params(&range));
        let error = parse(&all, &gadgets(), &ReadScope::testing_all(), Limits::new(200, 3)).unwrap_err();
        assert_eq!(
            (error.parameter.as_str(), error.detail.as_str()),
            (*parameter, *detail),
            "{pairs:?}"
        );
    }
    // R3: both bounds on the bucketed field.
    for pairs in [
        &[("groupBy", "seen"), ("timeBucket", "day")][..],
        &[
            ("groupBy", "seen"),
            ("timeBucket", "day"),
            ("filter[seen][gte]", "2026-03-01T00:00:00Z"),
        ][..],
        &[
            ("groupBy", "seen"),
            ("timeBucket", "day"),
            ("filter[born][lt]", "2026-03-04"),
        ][..],
    ] {
        let error = parse(
            &params(pairs),
            &gadgets(),
            &ReadScope::testing_all(),
            Limits::new(200, 3),
        )
        .unwrap_err();
        assert_eq!(
            (error.parameter.as_str(), error.detail.as_str()),
            ("timeBucket", "timeBucket needs filter[seen][gte] and filter[seen][lt]"),
            "{pairs:?}"
        );
    }
    // Too many buckets is decided at parse, before any read (R7).
    let year = bucketed(&[
        ("groupBy", "seen"),
        ("timeBucket", "minute"),
        ("filter[seen][gte]", "2026-01-01T00:00:00Z"),
        ("filter[seen][lt]", "2027-01-01T00:00:00Z"),
    ]);
    assert!(year.bucket.unwrap().thresholds.is_none());
}

/// R4, R7: the statement bins by the thresholds, ordered by bucket; the canonical request holds
/// the bucket and the zone.
#[test]
fn bucket_sql_bins_by_thresholds() {
    let query = bucketed(&[
        ("groupBy", "seen,colour"),
        ("timeBucket", "day"),
        ("timeZone", "Europe/Berlin"),
        ("filter[seen][gte]", "2026-02-28T23:00:00Z"),
        ("filter[seen][lt]", "2026-03-02T23:00:00Z"),
    ]);
    let bucket = query.bucket.as_ref().unwrap();
    assert_eq!(bucket.len(), 2);
    assert_eq!(bucket.zone.as_deref(), Some("Europe/Berlin"));
    let source = Source::for_test("gadget", Uuid::nil());
    let (text, values) = sql::build(&select(&source, &gadgets(), &query, &ReadScope::testing_all(), 10));
    assert!(
        text.contains(r#"width_bucket("t"."seen", CAST($"#) && text.contains(r#"AS timestamptz[])) AS "_kn_bucket""#),
        "{text}"
    );
    assert!(text.contains(r#"GROUP BY "t"."_kn_bucket", "t"."colour""#), "{text}");
    assert!(text.contains(r#"ORDER BY "t"."_kn_bucket" ASC"#), "{text}");
    assert_eq!(text.matches("width_bucket").count(), 1, "{text}");
    assert!(!text.contains("COUNT(*) DESC"), "{text}");
    assert!(
        format!("{values:?}").contains("{2026-02-28T23:00:00Z,2026-03-01T23:00:00Z,2026-03-02T23:00:00Z}"),
        "{values:?}"
    );
    let names: Vec<&str> = query.canonical.iter().map(|(k, _)| k.as_str()).collect();
    assert!(
        names.contains(&"timeBucket") && names.contains(&"timeZone"),
        "{names:?}"
    );
    // A DATE has no zone: the answer echoes null.
    let dated = bucketed(&[
        ("groupBy", "born"),
        ("timeBucket", "day"),
        ("timeZone", "Europe/Berlin"),
        ("filter[born][gte]", "2026-03-01"),
        ("filter[born][lt]", "2026-03-04"),
    ]);
    assert_eq!(dated.bucket.as_ref().unwrap().zone, None);
    let (text, _) = sql::build(&select(&source, &gadgets(), &dated, &ReadScope::testing_all(), 10));
    assert!(text.contains("AS date[])"), "{text}");
}

/// R5: every bucket × every other key combination that occurs, by bucket then key, an empty cell
/// `count` 0 with null measures; past `max_groups` there is no answer.
#[test]
fn fill_cross_product() {
    let query = bucketed(&[
        ("groupBy", "seen,colour"),
        ("timeBucket", "day"),
        ("sumOf", "size"),
        ("filter[seen][gte]", "2026-03-01T00:00:00Z"),
        ("filter[seen][lt]", "2026-03-04T00:00:00Z"),
    ]);
    let rows = vec![
        r#"{"count": 2, "k0": 1, "k1": "RED", "sum0": 8}"#.to_owned(),
        r#"{"count": 1, "k0": 3, "k1": "BLUE", "sum0": 4}"#.to_owned(),
        r#"{"count": 1, "k0": 3, "k1": null, "sum0": null}"#.to_owned(),
    ];
    let found = groups(&gadgets(), &query, &rows, 1000, 6).unwrap().unwrap();
    let cells: Vec<(String, Value, u64, Value)> = found
        .iter()
        .map(|g| {
            (
                g.key["seen"].as_str().unwrap().to_owned(),
                g.key["colour"].clone(),
                g.count,
                g.measures[0].1["size"].clone(),
            )
        })
        .collect();
    let day = |d: u8| format!("2026-03-0{d}T00:00:00Z");
    let expected = vec![
        (day(1), json!("BLUE"), 0, Value::Null),
        (day(1), json!("RED"), 2, json!(8)),
        (day(1), Value::Null, 0, Value::Null),
        (day(2), json!("BLUE"), 0, Value::Null),
        (day(2), json!("RED"), 0, Value::Null),
        (day(2), Value::Null, 0, Value::Null),
        (day(3), json!("BLUE"), 1, json!(4)),
        (day(3), json!("RED"), 0, Value::Null),
        (day(3), Value::Null, 1, Value::Null),
    ];
    let normalized: Vec<(String, Value, u64, Value)> = cells
        .into_iter()
        .map(|(k, c, n, s)| (k.parse::<Timestamp>().unwrap().to_string(), c, n, s))
        .collect();
    assert_eq!(normalized, expected);
    assert!(groups(&gadgets(), &query, &rows, 8, 6).unwrap().is_none());
    // No other key and no row: one empty group per bucket.
    let alone = bucketed(&[
        ("groupBy", "seen"),
        ("timeBucket", "day"),
        ("filter[seen][gte]", "2026-03-01T00:00:00Z"),
        ("filter[seen][lte]", "2026-03-02T00:00:00Z"),
    ]);
    let empty = groups(&gadgets(), &alone, &[], 1000, 6).unwrap().unwrap();
    assert_eq!(empty.iter().map(|g| g.count).collect::<Vec<_>>(), [0, 0]);
}
