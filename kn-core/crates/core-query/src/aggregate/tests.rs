#![allow(clippy::unwrap_used)]

use serde_json::{Value, json};
use uuid::Uuid;

use super::{AggregateQuery, Limits, Measure, average, groups, id_of, parse, select};
use crate::error::QueryError;
use crate::scope::ReadScope;
use crate::sql::{self, Source};
use crate::testing::{gadgets, params};

fn limits() -> Limits {
    Limits::new(200, 3)
}

fn parsed(pairs: &[(&str, &str)]) -> Result<AggregateQuery, QueryError> {
    parse(&params(pairs), &gadgets(), &ReadScope::testing_all(), limits())
}

/// The parameters' rules and errors, each naming the parameter as sent.
#[test]
fn parameter_errors() {
    type Case<'a> = (&'a [(&'a str, &'a str)], &'a str, &'a str);
    let cases: &[Case<'_>] = &[
        (
            &[("groupBy", "nope")],
            "groupBy",
            "Field 'nope' does not exist in collection 'gadgets'",
        ),
        (
            &[("groupBy", "token")],
            "groupBy",
            "Field 'token' does not exist in collection 'gadgets'",
        ),
        (&[("groupBy", "")], "groupBy", "groupBy needs at least one field name"),
        (
            &[("groupBy", "name,,size")],
            "groupBy",
            "groupBy needs at least one field name",
        ),
        (
            &[("groupBy", "name,size,born,seen")],
            "groupBy",
            "groupBy names more than 3 fields",
        ),
        (
            &[("avgOf", "name")],
            "avgOf",
            "avgOf does not apply to field 'name' of type STRING",
        ),
        (
            &[("sumOf", "born")],
            "sumOf",
            "sumOf does not apply to field 'born' of type DATE",
        ),
        (
            &[("minOf", "active")],
            "minOf",
            "minOf does not apply to field 'active' of type BOOLEAN",
        ),
        (
            &[("maxOf", "nope")],
            "maxOf",
            "Field 'nope' does not exist in collection 'gadgets'",
        ),
    ];
    for (pairs, parameter, detail) in cases {
        let error = parsed(pairs).unwrap_err();
        assert_eq!(
            (error.parameter.as_str(), error.detail.as_str()),
            (*parameter, *detail),
            "{pairs:?}"
        );
    }
    // A field outside the read scope's field set is unknown.
    let narrow = ReadScope::testing_all().testing_fields(&["name"]);
    let error = parse(&params(&[("sumOf", "size")]), &gadgets(), &narrow, limits()).unwrap_err();
    assert_eq!(error.detail, "Field 'size' does not exist in collection 'gadgets'");
}

/// Identity: the canonical parameters are sorted by name, field lists in request order, and the
/// id is the first 16 bytes of the SHA-256 of `links.self`.
#[test]
fn canonical_request() {
    let a = parsed(&[("sumOf", "size,ratio"), ("groupBy", "name"), ("filter[size][gt]", "1")]).unwrap();
    let b = parsed(&[("filter[size][gt]", "1"), ("groupBy", "name"), ("sumOf", "size,ratio")]).unwrap();
    assert_eq!(a.canonical, b.canonical);
    let names: Vec<&str> = a.canonical.iter().map(|(k, _)| k.as_str()).collect();
    assert_eq!(names, ["filter[size][gt]", "groupBy", "sumOf"]);
    assert_eq!(a.canonical[2].1, "size,ratio");
    let id = id_of("/acme/api/tickets/_aggregate?avgOf=rating&groupBy=status&sumOf=rating");
    assert_eq!(id.len(), 32);
    assert!(id.chars().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()));
}

/// C15: one bound `SELECT … GROUP BY` with the filters and the scope in `WHERE`, groups by count
/// then keys in byte order, nulls last, at most `max_groups + 1`.
#[test]
fn group_by_sql_is_bound() {
    let query = parsed(&[
        ("groupBy", "name,size"),
        ("avgOf", "ratio"),
        ("filter[colour][eq]", "RED"),
    ])
    .unwrap();
    let source = Source::for_test("gadget", Uuid::nil());
    let (text, values) = sql::build(&select(&source, &gadgets(), &query, &ReadScope::testing_all(), 10));
    assert!(text.contains(r#"GROUP BY "t"."name", "t"."size""#), "{text}");
    assert!(
        text.contains(r#"ORDER BY COUNT(*) DESC, convert_to("t"."name", $"#) && text.contains("NULLS LAST"),
        "{text}"
    );
    assert!(text.contains(r#"AVG(CAST("t"."ratio" AS numeric))"#), "{text}");
    assert!(text.contains(r#""t"."colour" = $"#), "{text}");
    assert!(text.ends_with("LIMIT $8"), "{text}");
    assert!(!text.contains("'RED'"), "values are bound: {text}");
    assert_eq!(
        values.0.0.len(),
        8,
        "the member names, the tenant, the filter, the encoding, the limit"
    );
    // Without groupBy: one row, no grouping, no limit.
    let total = parsed(&[("sumOf", "size")]).unwrap();
    let (text, _) = sql::build(&select(&source, &gadgets(), &total, &ReadScope::testing_all(), 10));
    assert!(!text.contains("GROUP BY") && !text.contains("LIMIT"), "{text}");
}

/// C18: the average is exact, rounded half-even to the scale; nulls stay null.
#[test]
fn avg_is_exact_and_rounded() {
    let cases = [
        ("2.6666666666666667", 6, json!(2.666667)),
        ("4.0000000000000000", 6, json!(4)),
        ("0.1250000", 2, json!(0.12)),
        ("0.1350000", 2, json!(0.14)),
        ("3.25", 0, json!(3)),
    ];
    for (text, scale, expected) in cases {
        assert_eq!(average(&json!(text), scale), expected, "{text} at {scale}");
    }
    assert_eq!(average(&Value::Null, 6), Value::Null);
}

/// The rows as groups; past `max_groups` there is no answer.
#[test]
fn rows_become_groups() {
    let query = parsed(&[("groupBy", "name"), ("sumOf", "size")]).unwrap();
    let rows = vec![
        r#"{"count": 2, "k0": "a", "sum0": 5}"#.to_owned(),
        r#"{"count": 1, "k0": null, "sum0": null}"#.to_owned(),
    ];
    let groups = groups(&gadgets(), &query, &rows, 2, 6).unwrap().unwrap();
    assert_eq!(groups[0].key, json!({"name": "a"}).as_object().unwrap().clone());
    assert_eq!(groups[0].count, 2);
    assert_eq!(
        groups[0].measures,
        vec![(Measure::Sum, json!({"size": 5}).as_object().unwrap().clone())]
    );
    assert_eq!(groups[1].key["name"], Value::Null);
    assert!(super::groups(&gadgets(), &query, &rows, 1, 6).unwrap().is_none());
}

/// Kn-dev spec p10/03 R28: a sum, minimum or maximum of an amount is a money object in the
/// group's currency (a fixed field's code, or the group key's); an average is rounded once to the
/// currency's exponent by the setting's mode; null stays null; an open amount is refused.
#[test]
fn a_money_measure_is_a_money_object() {
    use crate::testing::tills;
    let tills = tills();
    let parse_tills = |pairs: &[(&str, &str)]| parse(&params(pairs), &tills, &ReadScope::testing_all(), limits());
    let fixed = parse_tills(&[("sumOf", "fixed.amount"), ("avgOf", "fixed.amount")]).unwrap();
    let rows = vec![r#"{"count": 3, "sum0": "1005", "avg0": "335.0000000000000000"}"#.to_owned()];
    let groups = groups(&tills, &fixed, &rows, 10, 6).unwrap().unwrap();
    let sum = groups[0].measures.iter().find(|(m, _)| *m == Measure::Sum).unwrap().1["fixed.amount"].clone();
    assert_eq!(sum, json!({"amount": "10.05", "currency": "USD"}));
    let avg = groups[0].measures.iter().find(|(m, _)| *m == Measure::Avg).unwrap().1["fixed.amount"].clone();
    assert_eq!(avg, json!({"amount": "3.35", "currency": "USD"}));

    // Grouped by the currency, each group sums in its own.
    let by_currency = parse_tills(&[("groupBy", "open.currency"), ("sumOf", "open.amount")]).unwrap();
    let rows = vec![
        r#"{"count": 1, "k0": "USD", "sum0": "250"}"#.to_owned(),
        r#"{"count": 1, "k0": "JPY", "sum0": "250"}"#.to_owned(),
        r#"{"count": 1, "k0": "EUR", "sum0": null}"#.to_owned(),
    ];
    let groups = super::groups(&tills, &by_currency, &rows, 10, 6).unwrap().unwrap();
    let sums: Vec<Value> = groups.iter().map(|g| g.measures[0].1["open.amount"].clone()).collect();
    assert_eq!(sums[0], json!({"amount": "2.50", "currency": "USD"}));
    assert_eq!(
        sums[1],
        json!({"amount": "250", "currency": "JPY"}),
        "a zero-exponent currency"
    );
    assert_eq!(sums[2], Value::Null);

    // An open amount with no currency to close it is refused.
    let open = parse_tills(&[("sumOf", "open.amount")]).unwrap_err();
    assert_eq!(open.code, Some("moneyCurrencyOpen"), "{open:?}");
}
