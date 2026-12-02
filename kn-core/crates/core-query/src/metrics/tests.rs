#![allow(clippy::unwrap_used)]

use std::collections::BTreeMap;

use futures::FutureExt as _;
use jiff::Timestamp;
use jiff::tz::TimeZone;
use serde_json::{Map, Value, json};

use super::range::{self, Window};
use super::*;
use crate::aggregate::{self, Group, Limits as AggregateLimits};
use crate::grammar;
use crate::scope::ReadScope;
use crate::testing::gadgets;

const VECTORS: &str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/date-range-vectors/resolve.json"));

fn ts(text: &str) -> Timestamp {
    text.parse().unwrap()
}

fn window(from: &str, to: &str) -> Window {
    Window {
        from: from.into(),
        to: to.into(),
    }
}

/// R10, p2/43 R30: every vector of kn-protocol `ui/conformance/date-range/resolve.json`.
#[test]
fn presets_match_date_range_vectors() {
    let file: Value = serde_json::from_str(VECTORS).unwrap();
    let mut checked = 0;
    for case in file["cases"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let date = case["granularity"] == "date";
        let zone_name = case["timeZone"].as_str().unwrap();
        let zone = if zone_name == "UTC" {
            TimeZone::UTC
        } else {
            TimeZone::get(zone_name).unwrap()
        };
        let week_start = i8::try_from(case["weekStart"].as_i64().unwrap()).unwrap();
        let (current, previous) = match case.get("custom") {
            Some(custom) => {
                range::resolve_custom(custom["from"].as_str().unwrap(), custom["to"].as_str().unwrap(), date).unwrap()
            }
            None => range::resolve_preset(
                case["preset"]["key"].as_str().unwrap(),
                ts(case["now"].as_str().unwrap()),
                &zone,
                week_start,
                date,
            )
            .unwrap(),
        };
        let expected = &case["expected"];
        assert_eq!(expected["from"], json!(current.from), "{name}: from");
        assert_eq!(expected["to"], json!(current.to), "{name}: to");
        assert_eq!(expected["previousFrom"], json!(previous.from), "{name}: previousFrom");
        assert_eq!(expected["previousTo"], json!(previous.to), "{name}: previousTo");
        checked += 1;
    }
    assert!(checked >= 20, "every vector ran: {checked}");
}

/// R11: `previous-year` moves the range back one calendar year, 29 February clamped.
#[test]
fn previous_year_clamps_feb_29() {
    let leap = range::previous_year(&window("2028-02-29", "2028-03-01"), &TimeZone::UTC, true).unwrap();
    assert_eq!(leap, window("2027-02-28", "2027-03-01"));
    let instants = range::previous_year(
        &window("2028-02-29T12:00:00Z", "2028-03-31T00:00:00Z"),
        &TimeZone::UTC,
        false,
    )
    .unwrap();
    assert_eq!(instants, window("2027-02-28T12:00:00Z", "2027-03-31T00:00:00Z"));
    // In a zone, the local wall time moves back: Berlin's 1 July 00:00 is 22:00Z the day before.
    let berlin = TimeZone::get("Europe/Berlin").unwrap();
    let local = range::previous_year(&window("2026-06-30T22:00:00Z", "2026-07-31T22:00:00Z"), &berlin, false).unwrap();
    assert_eq!(local, window("2025-06-30T22:00:00Z", "2025-07-31T22:00:00Z"));
}

fn cell(bucket: Option<usize>, start: Option<&str>, team: Option<&str>, value: Option<&str>) -> Cell {
    let mut key = Map::new();
    if let Some(start) = start {
        key.insert("seen".into(), json!(start));
    }
    if let Some(team) = team {
        key.insert("team".into(), json!(team));
    }
    let dims: Vec<String> = team.map(|_| "team".to_owned()).into_iter().collect();
    Cell {
        bucket,
        dims: dims_of(&key, &dims),
        key,
        value: value.map(str::to_owned),
    }
}

fn days(n: usize, month: &str, team: Option<&str>) -> Vec<Cell> {
    (0..n)
        .map(|i| {
            let start = format!("{month}-{:02}", i + 1);
            cell(Some(i), Some(&start), team, Some(&(i + 1).to_string()))
        })
        .collect()
}

/// R11: "this month by day" against February: the current buckets past its end are `null`.
#[test]
fn fewer_previous_buckets_are_null() {
    let paired = pair(days(31, "2026-03", None), Some(days(28, "2026-02", None)), Some("seen"));
    assert_eq!(paired.len(), 31);
    assert_eq!(paired[27].previous, Some(Some("28".to_owned())));
    assert_eq!(paired[27].key["seen"], json!("2026-03-28"));
    for p in &paired[28..] {
        assert_eq!(p.previous, Some(None), "{:?}", p.key);
    }
}

/// R11: the previous range's extra buckets are dropped.
#[test]
fn extra_previous_buckets_are_dropped() {
    let paired = pair(days(28, "2026-02", None), Some(days(31, "2026-01", None)), Some("seen"));
    assert_eq!(paired.len(), 28);
    assert!(
        paired
            .iter()
            .all(|p| p.key["seen"].as_str().unwrap().starts_with("2026-02"))
    );
    assert_eq!(paired[27].previous, Some(Some("28".to_owned())));
}

/// R11: with a bucket and a dimension, a group pairs by (i-th bucket, key), and each bucket
/// holds the union of its pair's keys, a key of one side only `null` on the other.
#[test]
fn bucket_and_dimension_pair_together() {
    let current = vec![
        cell(Some(0), Some("2026-03-01"), Some("a"), Some("1")),
        cell(Some(0), Some("2026-03-01"), Some("b"), Some("2")),
        cell(Some(1), Some("2026-03-02"), Some("a"), Some("3")),
    ];
    let previous = vec![
        cell(Some(0), Some("2026-02-01"), Some("b"), Some("20")),
        cell(Some(0), Some("2026-02-01"), Some("c"), Some("30")),
        cell(Some(1), Some("2026-02-02"), Some("a"), Some("40")),
    ];
    let paired = pair(current, Some(previous), Some("seen"));
    let rows: Vec<(Value, Value, Option<Val>, Val)> = paired
        .iter()
        .map(|p| {
            (
                p.key["seen"].clone(),
                p.key["team"].clone(),
                p.previous.clone(),
                p.value.clone(),
            )
        })
        .collect();
    assert_eq!(
        rows,
        vec![
            (json!("2026-03-01"), json!("a"), Some(None), Some("1".into())),
            (
                json!("2026-03-01"),
                json!("b"),
                Some(Some("20".into())),
                Some("2".into())
            ),
            (json!("2026-03-01"), json!("c"), Some(Some("30".into())), None),
            (
                json!("2026-03-02"),
                json!("a"),
                Some(Some("40".into())),
                Some("3".into())
            ),
        ]
    );
    // Without a bucket, the same union by key.
    let flat = pair(
        vec![cell(None, None, Some("a"), Some("1"))],
        Some(vec![cell(None, None, Some("b"), Some("2"))]),
        None,
    );
    assert_eq!(flat.len(), 2);
    assert_eq!(
        (flat[0].value.clone(), flat[0].previous.clone()),
        (Some("1".into()), Some(None))
    );
    assert_eq!(
        (flat[1].value.clone(), flat[1].previous.clone()),
        (None, Some(Some("2".into())))
    );
}

/// R13: a ratio is exact at the scale, `null` on a zero denominator; deltas likewise.
#[test]
fn decimal_arithmetic() {
    let v = |t: &str| Some(t.to_owned());
    assert_eq!(ratio(&v("1"), &v("3"), 6), v("0.333333"));
    assert_eq!(ratio(&v("1"), &v("0"), 6), None);
    assert_eq!(ratio(&None, &v("2"), 6), None);
    assert_eq!(delta(&v("12.50"), &v("10")), v("2.50"));
    assert_eq!(delta_ratio(&v("42"), &v("35"), 6), v("0.2"));
    assert_eq!(delta_ratio(&v("1"), &v("0"), 6), None);
    assert_eq!(delta_ratio(&v("5"), &v("-10"), 6), v("1.5"));
    assert_eq!(delta(&v("2026-01-01"), &v("1")), None);
}

#[test]
fn typed_filters_become_list_parameters() {
    let filter = json!({"colour": {"neq": "RED", "in": "RED,BLUE"}, "active": {"eq": true}, "size": {"gte": 3}});
    let mut params = filter_params(filter.as_object().unwrap());
    params.sort();
    assert_eq!(
        params,
        vec![
            ("filter[active][eq]".to_owned(), "true".to_owned()),
            ("filter[colour][in]".to_owned(), "RED,BLUE".to_owned()),
            ("filter[colour][neq]".to_owned(), "RED".to_owned()),
            ("filter[size][gte]".to_owned(), "3".to_owned()),
        ]
    );
}

fn metric(row: Value) -> Metric {
    Metric::from_record(row.as_object().unwrap()).unwrap()
}

fn counted() -> Metric {
    metric(json!({
        "name": "open-gadgets",
        "displayName": "Open gadgets",
        "synonyms": ["backlog"],
        "collection": "gadgets",
        "measure": {"kind": "count"},
        "filter": {"colour": {"neq": "RED"}},
        "timeField": "seen",
        "dimensions": [{"field": "colour"}, {"field": "size", "label": "Size"}],
        "goodDirection": "down",
        "defaultRange": "30d",
        "active": true
    }))
}

fn clock() -> Clock {
    Clock {
        now: ts("2026-03-10T12:00:00Z"),
        week_start: 1,
    }
}

fn p(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
    pairs.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect()
}

/// R7: served without the base filter or a side's filter; `filter[q]` reads synonyms.
#[test]
fn served_definition_leaves_out_filters() {
    let ratio = metric(json!({
        "name": "win-rate", "displayName": "Win rate", "collection": "gadgets",
        "measure": {"kind": "ratio",
            "numerator": {"kind": "count", "filter": {"colour": {"eq": "BLUE"}}},
            "denominator": {"kind": "count"}},
        "filter": {"active": {"eq": true}},
        "dimensions": [{"field": "colour", "label": {"$message": "x.colour"}}]
    }));
    let messages = BTreeMap::from([("x.colour".to_owned(), "Colour".to_owned())]);
    let served = ratio.definition_attributes(&gadgets(), &messages);
    assert_eq!(
        served["measure"],
        json!({"kind": "ratio", "numerator": {"kind": "count"}, "denominator": {"kind": "count"}})
    );
    assert!(served.get("filter").is_none());
    assert_eq!(served["dimensions"], json!([{"field": "colour", "label": "Colour"}]));
    assert_eq!(served["format"], json!({"kind": "percent"}));
    assert_eq!(served["defaultRange"], Value::Null);
    assert!(counted().matches("BACKLOG"));
    assert!(!counted().matches("nothing"));
    // A named field the scope hides makes the metric invisible.
    assert!(counted().visible(&gadgets(), &ReadScope::testing_all()));
    let hidden = ReadScope::testing_all().testing_fields(&["seen", "size", "name"]);
    assert!(!counted().visible(&gadgets(), &hidden));
}

/// R9, R10: the parameters a query may send.
#[test]
fn parameters_are_checked() {
    let m = counted();
    let time = Some(TimeKind::Datetime);
    let refused = |params: &[(&str, &str)]| match ask(&m, time, &p(params), &clock(), false) {
        Err(Refusal::Invalid { parameter, .. }) => parameter,
        other => panic!("{other:?}"),
    };
    assert_eq!(refused(&[("groupBy", "name")]), Some("groupBy".into()));
    assert_eq!(refused(&[("filter[name][eq]", "x")]), Some("filter[name][eq]".into()));
    assert_eq!(
        refused(&[("rangePreset", "7d"), ("rangeFrom", "2026-01-01T00:00:00Z")]),
        Some("rangeFrom".into())
    );
    assert_eq!(refused(&[("sort", "x")]), Some("sort".into()));
    assert_eq!(refused(&[("compareTo", "last")]), Some("compareTo".into()));
    assert_eq!(refused(&[("timeZone", "Mars/Olympus")]), Some("timeZone".into()));
    // No range: the default range.
    let asked = ask(&m, time, &[], &clock(), false).unwrap();
    let range = asked.range.unwrap();
    assert_eq!(range.preset.as_deref(), Some("30d"));
    assert_eq!(range.current, window("2026-02-08T12:00:00Z", "2026-03-10T12:00:00Z"));
    assert_eq!(asked.canonical, vec![("timeZone".to_owned(), "UTC".to_owned())]);
    // A metric with no time field refuses a range.
    let timeless = Metric {
        time_field: None,
        ..counted()
    };
    match ask(&timeless, None, &p(&[("rangePreset", "7d")]), &clock(), false) {
        Err(Refusal::Invalid { parameter, detail }) => {
            assert_eq!(parameter.as_deref(), Some("rangePreset"));
            assert_eq!(detail, "metric open-gadgets has no time field");
        }
        other => panic!("{other:?}"),
    }
}

/// What the fake recorded.
#[derive(Debug, Clone, PartialEq)]
enum Call {
    Decide(String),
    Aggregate {
        decision: u32,
        params: Vec<(String, String)>,
    },
    Labels {
        decision: u32,
        field: String,
    },
    Messages,
}

/// A recording fake of one transaction: each decision gets a number; every aggregate is parsed
/// with `_aggregate`'s own parser against `gadgets`, so the compiled reads are real ones.
struct Fake {
    calls: Vec<Call>,
    next: u32,
    collection: core_model::Collection,
    scope: ReadScope,
}

impl Fake {
    fn new() -> Self {
        Fake {
            calls: Vec::new(),
            next: 0,
            collection: gadgets(),
            scope: ReadScope::testing_all(),
        }
    }

    fn decisions(&self) -> usize {
        self.calls.iter().filter(|c| matches!(c, Call::Decide(_))).count()
    }

    fn aggregates(&self) -> Vec<(u32, Vec<(String, String)>)> {
        self.calls
            .iter()
            .filter_map(|c| match c {
                Call::Aggregate { decision, params } => Some((*decision, params.clone())),
                _ => None,
            })
            .collect()
    }
}

#[derive(Debug)]
struct Failed(Refusal);

impl From<Refusal> for Failed {
    fn from(refusal: Refusal) -> Self {
        Failed(refusal)
    }
}

fn groups_of(query: &aggregate::AggregateQuery) -> Vec<Group> {
    let measures = |n: u64| {
        query
            .measures
            .iter()
            .map(|(m, fields)| (*m, fields.iter().map(|f| (f.name.clone(), json!(n))).collect()))
            .collect()
    };
    if query.group_by.is_empty() {
        return vec![Group {
            key: Map::new(),
            count: 10,
            measures: measures(10),
        }];
    }
    let starts: Vec<Value> = match query.bucket.as_ref().and_then(|b| b.thresholds.as_ref()) {
        Some(thresholds) => thresholds[..thresholds.len() - 1]
            .iter()
            .map(|t| json!(t.text()))
            .collect(),
        None => vec![Value::Null],
    };
    let bucketed = query.bucket.is_some();
    let mut out = Vec::new();
    for (i, start) in starts.iter().enumerate() {
        for (j, dim) in ["BLUE", "GREEN"].iter().enumerate() {
            let mut key = Map::new();
            for (k, field) in query.group_by.iter().enumerate() {
                let value = if bucketed && k == 0 { start.clone() } else { json!(dim) };
                key.insert(field.name.clone(), value);
            }
            let n = (i + j + 1) as u64;
            out.push(Group {
                key,
                count: n,
                measures: measures(n),
            });
        }
    }
    out
}

/// A decision of the fake: its number, and what it carries.
struct Decided {
    id: u32,
    collection: core_model::Collection,
    scope: ReadScope,
}

impl Reads for Fake {
    type Decision = Decided;
    type Error = Failed;

    fn decide<'a>(&'a mut self, collection: &'a str) -> BoxFuture<'a, Result<Option<Decided>, Failed>> {
        self.calls.push(Call::Decide(collection.to_owned()));
        self.next += 1;
        let decided = (collection == "gadgets").then(|| Decided {
            id: self.next,
            collection: self.collection.clone(),
            scope: self.scope.clone(),
        });
        async move { Ok(decided) }.boxed()
    }

    fn subject<'d>(&self, decision: &'d Decided) -> (&'d core_model::Collection, &'d ReadScope) {
        (&decision.collection, &decision.scope)
    }

    fn aggregate<'a>(&'a mut self, decision: &'a Decided, read: &'a Read) -> BoxFuture<'a, Result<Aggregated, Failed>> {
        self.calls.push(Call::Aggregate {
            decision: decision.id,
            params: read.params.clone(),
        });
        let limits = AggregateLimits::new(200, 3);
        let mut query = aggregate::parse(&read.params, &self.collection, &self.scope, limits)
            .unwrap_or_else(|e| panic!("{e:?} in {:?}", read.params));
        for set in &read.narrowing {
            query
                .filters
                .extend(grammar::filters(set, &self.collection, 200).unwrap());
        }
        let groups = groups_of(&query);
        let unit = query.bucket.as_ref().map(|b| b.unit);
        async move { Ok(Aggregated { groups, unit }) }.boxed()
    }

    fn labels<'a>(
        &'a mut self,
        decision: &'a Decided,
        field: &'a str,
        keys: &'a [Value],
    ) -> BoxFuture<'a, Result<Vec<String>, Failed>> {
        self.calls.push(Call::Labels {
            decision: decision.id,
            field: field.to_owned(),
        });
        let texts = keys.iter().map(|k| format!("label {k}")).collect();
        async move { Ok(texts) }.boxed()
    }

    fn messages<'a>(&'a mut self, _keys: &'a [String]) -> BoxFuture<'a, Result<BTreeMap<String, String>, Failed>> {
        self.calls.push(Call::Messages);
        async { Ok(BTreeMap::new()) }.boxed()
    }
}

fn limits() -> Limits {
    Limits {
        max_groups: 1000,
        avg_scale: 6,
        max_driver_dimensions: 5,
        drivers_top: 5,
    }
}

/// R12: a ratio over a bucket and a dimension with a comparison is eight aggregates, all under
/// the one decision of the metric's collection, in the one transaction the fake stands for.
#[test]
fn one_transaction_one_decision() {
    let m = metric(json!({
        "name": "blue-share", "displayName": "Blue share", "collection": "gadgets",
        "measure": {"kind": "ratio",
            "numerator": {"kind": "sum", "field": "size", "filter": {"colour": {"eq": "BLUE"}}},
            "denominator": {"kind": "sum", "field": "size"}},
        "filter": {"active": {"eq": true}},
        "timeField": "seen",
        "dimensions": [{"field": "colour"}]
    }));
    let mut fake = Fake::new();
    let params = p(&[
        ("rangePreset", "last-week"),
        ("timeBucket", "auto"),
        ("groupBy", "colour"),
        ("compareTo", "previous"),
        ("filter[colour][neq]", "RED"),
    ]);
    let (attributes, canonical) = results(&mut fake, &m, &params, &clock(), &limits())
        .now_or_never()
        .unwrap()
        .unwrap();
    assert_eq!(fake.decisions(), 1, "{:?}", fake.calls);
    assert_eq!(fake.calls[0], Call::Decide("gadgets".into()));
    let aggregates = fake.aggregates();
    assert_eq!(aggregates.len(), 8);
    assert!(aggregates.iter().all(|(d, _)| *d == 1));
    // `auto` is resolved once; the previous range and the denominator reuse the unit.
    assert_eq!(attributes["timeBucket"], json!("day"));
    assert!(
        aggregates
            .iter()
            .filter(|(_, params)| params.iter().any(|(k, _)| k == "timeBucket"))
            .skip(1)
            .all(|(_, params)| params.iter().any(|(k, v)| k == "timeBucket" && v == "day"))
    );
    // Labels: one call for the one dimension, under the same decision.
    let labels: Vec<&Call> = fake.calls.iter().filter(|c| matches!(c, Call::Labels { .. })).collect();
    assert_eq!(
        labels,
        vec![&Call::Labels {
            decision: 1,
            field: "colour".into()
        }]
    );
    assert_eq!(attributes["groupBy"], json!(["seen", "colour"]));
    assert_eq!(attributes["groups"].as_array().unwrap().len(), 14);
    let first = &attributes["groups"][0];
    assert_eq!(first["label"], json!({"colour": "label \"BLUE\""}));
    assert_eq!(first["value"], json!("1"));
    assert!(first.get("previous").is_some() && first.get("deltaRatio").is_some());
    assert_eq!(attributes["total"]["value"], json!("1"));
    assert_eq!(attributes["range"]["preset"], json!("last-week"));
    assert!(canonical.windows(2).all(|w| w[0] <= w[1]));
    // A collection the caller may not read is the same 404 as an unknown metric.
    let elsewhere = Metric {
        collection: "secret".into(),
        ..m
    };
    let refused = results(&mut Fake::new(), &elsewhere, &[], &clock(), &limits())
        .now_or_never()
        .unwrap();
    assert!(matches!(refused, Err(Failed(Refusal::NotFound(_)))));
}

/// R15, R21: drivers read at most `2 × max-driver-dimensions` aggregates, all under one
/// decision, and rank by `abs(delta)`.
#[test]
fn drivers_reads_are_bounded_and_one_snapshot() {
    let m = metric(json!({
        "name": "gadget-count", "displayName": "Gadgets", "collection": "gadgets",
        "measure": {"kind": "count"},
        "timeField": "seen",
        "dimensions": [{"field": "name"}, {"field": "colour"}, {"field": "size"}, {"field": "big"},
            {"field": "active"}, {"field": "owner"}, {"field": "born"}]
    }));
    let mut fake = Fake::new();
    let (attributes, canonical) = drivers(&mut fake, &m, &p(&[("rangePreset", "7d")]), &clock(), &limits())
        .now_or_never()
        .unwrap()
        .unwrap();
    assert_eq!(fake.decisions(), 1);
    let aggregates = fake.aggregates();
    assert_eq!(aggregates.len(), 10, "2 × max-driver-dimensions");
    assert!(aggregates.iter().all(|(d, _)| *d == 1));
    let dimensions = attributes["dimensions"].as_array().unwrap();
    assert_eq!(dimensions.len(), 5);
    assert_eq!(dimensions[0]["field"], json!("name"));
    // The total is the sum of the first dimension's groups: 1 + 2 in both ranges.
    assert_eq!(
        attributes["total"],
        json!({"value": "3", "previous": "3", "delta": "0", "deltaRatio": "0"})
    );
    // A zero total delta has no share.
    assert_eq!(dimensions[0]["values"][0]["share"], Value::Null);
    assert!(canonical.contains(&("compareTo".to_owned(), "previous".to_owned())));
    // An average has no drivers.
    let avg = Metric {
        measure: MeasureDef::Simple(Simple {
            kind: Kind::Avg,
            field: Some("size".into()),
            filter: None,
        }),
        ..m
    };
    let refused = drivers(&mut Fake::new(), &avg, &[], &clock(), &limits())
        .now_or_never()
        .unwrap();
    match refused {
        Err(Failed(Refusal::Invalid { detail, .. })) => assert_eq!(detail, "drivers need a count or sum measure"),
        other => panic!("{other:?}"),
    }
}

/// R11, R12: the answer's union of keys is held to `max-groups`.
#[test]
fn the_union_of_keys_is_bounded() {
    let mut fake = Fake::new();
    let small = Limits {
        max_groups: 1,
        ..limits()
    };
    let refused = results(
        &mut fake,
        &counted(),
        &p(&[("groupBy", "colour"), ("compareTo", "previous")]),
        &clock(),
        &small,
    )
    .now_or_never()
    .unwrap();
    assert!(matches!(
        refused,
        Err(Failed(Refusal::TooLarge {
            limit: 1,
            parameter: "groupBy"
        }))
    ));
}

/// R14: a bucket's key is its start in `timeZone`, with the zone's offset on each side of a
/// daylight-saving change; a `DATE` key and a UTC key keep their form.
#[test]
fn bucket_keys_carry_the_zone_offset() {
    let berlin = TimeZone::get("Europe/Berlin").unwrap();
    assert_eq!(
        bucket_key("2026-02-28T23:00:00Z", &berlin).as_deref(),
        Some("2026-03-01T00:00:00+01:00")
    );
    assert_eq!(
        bucket_key("2026-03-31T22:00:00Z", &berlin).as_deref(),
        Some("2026-04-01T00:00:00+02:00")
    );
    assert_eq!(bucket_key("2026-03-01", &berlin), None);
    assert_eq!(
        bucket_key("2026-03-01T00:00:00Z", &TimeZone::UTC).as_deref(),
        Some("2026-03-01T00:00:00Z")
    );
}

/// R11, R14: month buckets across Berlin's DST change are keyed in the zone, and still pair with
/// the previous range's buckets by position.
#[test]
fn zoned_bucket_keys_still_pair_by_position() {
    let m = metric(json!({
        "name": "gadget-size", "displayName": "Gadget size", "collection": "gadgets",
        "measure": {"kind": "sum", "field": "size"},
        "timeField": "seen",
        "dimensions": [{"field": "colour"}]
    }));
    let params = p(&[
        ("rangeFrom", "2026-02-28T23:00:00Z"),
        ("rangeTo", "2026-04-30T22:00:00Z"),
        ("timeZone", "Europe/Berlin"),
        ("timeBucket", "month"),
        ("groupBy", "colour"),
        ("compareTo", "previous"),
    ]);
    let (attributes, _) = results(&mut Fake::new(), &m, &params, &clock(), &limits())
        .now_or_never()
        .unwrap()
        .unwrap();
    let groups = attributes["groups"].as_array().unwrap();
    let keys: Vec<(&str, &str)> = groups
        .iter()
        .map(|g| (g["key"]["seen"].as_str().unwrap(), g["key"]["colour"].as_str().unwrap()))
        .collect();
    assert_eq!(
        keys,
        [
            ("2026-03-01T00:00:00+01:00", "BLUE"),
            ("2026-03-01T00:00:00+01:00", "GREEN"),
            ("2026-04-01T00:00:00+02:00", "BLUE"),
            ("2026-04-01T00:00:00+02:00", "GREEN"),
        ]
    );
    // The previous range's first buckets, by position: the fake's value is bucket + colour + 1.
    let previous: Vec<&Value> = groups.iter().map(|g| &g["previous"]).collect();
    assert_eq!(previous, [&json!("1"), &json!("2"), &json!("2"), &json!("3")]);
    assert!(groups.iter().all(|g| g.get("label").unwrap().get("seen").is_none()));
}
