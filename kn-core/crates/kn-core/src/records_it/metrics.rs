//! The metric read routes over a migrated database (kn-dev spec p8/09 R7–R15): the `metrics`
//! rows read in the request's transaction, one decision for the metric's collection, and every
//! number an `_aggregate` read. The black-box cases are `acceptance/api/tests/metrics.spec.ts`;
//! these run the same routes behind the test gate.

use super::*;
use crate::metric_definitions::METRICS;

/// `deals` (`name`, `amount`, `stage`, `won`, `closed`), two in January 2026 and one in
/// December 2025, and the metric `deal-amount` over it.
async fn deals(h: &Harness) {
    h.define(
        "deals",
        Some("name"),
        json!([
            {"name": "name", "type": "STRING"},
            {"name": "amount", "type": "INTEGER"},
            {"name": "stage", "type": "STRING"},
            {"name": "won", "type": "BOOLEAN"},
            {"name": "closed", "type": "DATETIME"}
        ]),
        true,
    )
    .await;
    for (name, amount, stage, won, closed) in [
        ("a1", 10, "open", true, "2026-01-10T00:00:00Z"),
        ("b1", 5, "won", false, "2026-01-20T00:00:00Z"),
        ("a0", 4, "open", true, "2025-12-15T00:00:00Z"),
    ] {
        h.create(
            "deals",
            json!({"name": name, "amount": amount, "stage": stage, "won": won, "closed": closed}),
        )
        .await;
    }
    h.system_write(
        METRICS,
        None,
        json!({
            "name": "deal-amount",
            "displayName": "Deal amount",
            "description": "The amount of closed deals",
            "synonyms": ["pipeline"],
            "collection": "deals",
            "measure": {"kind": "sum", "field": "amount"},
            "filter": {"amount": {"gte": 1}},
            "timeField": "closed",
            "dimensions": [{"field": "stage", "label": "Stage"}, {"field": "won"}],
            "goodDirection": "up",
            "defaultRange": "30d",
            "active": true
        }),
    )
    .await;
}

const JANUARY: &str = "rangeFrom=2026-01-01T00:00:00Z&rangeTo=2026-02-01T00:00:00Z";

/// R7: the catalog lists the metric with its id and link, finds it by a synonym, and serves no
/// base filter.
#[sqlx::test(migrations = false)]
async fn the_catalog_lists_readable_metrics(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    deals(&h).await;
    let (status, body) = h.call(Method::GET, "metric-definitions?filter[q]=PIPE", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let data = body["data"].as_array().unwrap();
    assert_eq!(data.len(), 1, "{body}");
    assert_eq!(data[0]["id"], "deal-amount");
    assert_eq!(data[0]["type"], "metric-definitions");
    assert!(
        data[0]["links"]["self"]
            .as_str()
            .unwrap()
            .ends_with("/api/metric-definitions/deal-amount"),
        "{body}"
    );
    assert!(data[0]["attributes"].get("filter").is_none(), "{body}");
    assert_eq!(data[0]["attributes"]["dimensions"][0]["label"], "Stage");
    let (_, none) = h.call(Method::GET, "metric-definitions?filter[q]=nothing", None).await;
    assert_eq!(none["data"], json!([]), "{none}");
    let (status, one) = h.call(Method::GET, "metric-definitions/deal-amount", None).await;
    assert_eq!(status, StatusCode::OK, "{one}");
    assert_eq!(one["data"]["attributes"]["displayName"], "Deal amount");
}

/// R7, R8: a metric over a collection the caller may not read is neither listed nor answered.
#[sqlx::test(migrations = false)]
async fn an_unreadable_collection_hides_its_metric(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    deals(&h).await;
    h.deny("deals");
    let (status, body) = h.call(Method::GET, "metric-definitions", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"], json!([]), "{body}");
    for path in [
        "metric-definitions/deal-amount".to_owned(),
        format!("metric-definitions/deal-amount/results?{JANUARY}"),
    ] {
        let (status, body) = h.call(Method::GET, &path, None).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{path}: {body}");
        assert_eq!(code(&body), "METRIC_NOT_FOUND", "{body}");
    }
}

/// R9–R13: a total and groups over the range, with the previous range and the deltas, from one
/// transaction's reads.
#[sqlx::test(migrations = false)]
async fn results_total_group_and_compare(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    deals(&h).await;
    let (status, body) = h
        .call(
            Method::GET,
            &format!("metric-definitions/deal-amount/results?{JANUARY}&groupBy=won&compareTo=previous"),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let attributes = &body["data"]["attributes"];
    assert_eq!(body["data"]["type"], "metric-results");
    assert_eq!(attributes["total"]["value"], "15", "{body}");
    assert_eq!(attributes["total"]["previous"], "4", "{body}");
    assert_eq!(attributes["total"]["delta"], "11", "{body}");
    assert_eq!(attributes["groupBy"], json!(["won"]), "{body}");
    let groups = attributes["groups"].as_array().unwrap();
    let won: Vec<(Value, Value)> = groups
        .iter()
        .map(|g| (g["key"]["won"].clone(), g["value"].clone()))
        .collect();
    assert!(won.contains(&(json!(true), json!("10"))), "{body}");
    assert!(won.contains(&(json!(false), json!("5"))), "{body}");
    for group in groups {
        let label = group["label"]["won"].as_str().unwrap();
        assert!(
            !label.is_empty() && label != "true" && label != "false" && !label.starts_with("kn."),
            "{body}"
        );
    }
    let link = body["links"]["self"].as_str().unwrap();
    assert!(
        link.contains("compareTo=previous") && link.contains("timeZone=UTC"),
        "{link}"
    );
}

/// R9: an undeclared dimension, a filter off the dimensions and an unknown parameter are `400
/// INVALID_QUERY` at the parameter.
#[sqlx::test(migrations = false)]
async fn results_parameters_are_checked(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    deals(&h).await;
    for (query, parameter) in [
        ("groupBy=name", "groupBy"),
        ("filter[name][eq]=a1", "filter[name][eq]"),
        ("rangePreset=30d&rangeFrom=2026-01-01T00:00:00Z", "rangeFrom"),
    ] {
        let (status, body) = h
            .call(
                Method::GET,
                &format!("metric-definitions/deal-amount/results?{query}"),
                None,
            )
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{query}: {body}");
        assert_eq!(code(&body), "INVALID_QUERY", "{query}: {body}");
        assert_eq!(body["errors"][0]["source"]["parameter"], parameter, "{query}: {body}");
    }
}

/// R15: the drivers rank each dimension's values by the change against the previous range.
#[sqlx::test(migrations = false)]
async fn drivers_rank_what_moved(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    deals(&h).await;
    let (status, body) = h
        .call(
            Method::GET,
            &format!("metric-definitions/deal-amount/drivers?{JANUARY}"),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let attributes = &body["data"]["attributes"];
    assert_eq!(body["data"]["type"], "metric-drivers");
    assert_eq!(attributes["total"]["delta"], "11", "{body}");
    let stage = &attributes["dimensions"][0];
    assert_eq!(stage["field"], "stage", "{body}");
    assert_eq!(stage["label"], "Stage", "{body}");
    let first = &stage["values"][0];
    assert_eq!(first["key"], "open", "{body}");
    assert_eq!(first["delta"], "6", "{body}");
}

/// Kn-dev spec p9/05 R10: at an org node a metric's results and drivers count only the records
/// in the binding's reach; the root counts every one.
#[sqlx::test(migrations = false)]
async fn drivers_count_only_reach(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    deals(&h).await;
    let t = h.tree().await;
    for (name, amount, node) in [("at-a", 100, t.a), ("at-a1", 20, t.a1), ("at-b", 1000, t.b)] {
        h.at(
            "deals",
            node,
            json!({"name": name, "amount": amount, "stage": "open", "won": true, "closed": "2026-01-15T00:00:00Z"}),
        )
        .await;
    }
    let results = format!("metric-definitions/deal-amount/results?{JANUARY}");
    let drivers = format!("metric-definitions/deal-amount/drivers?{JANUARY}");
    let (status, body) = h.call(Method::GET, &results, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["attributes"]["total"]["value"], "1135", "{body}");
    h.bind(Some(t.a));
    let (status, body) = h.call(Method::GET, &results, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["attributes"]["total"]["value"], "120", "{body}");
    let (status, body) = h.call(Method::GET, &drivers, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    // The root's December deal is out of reach: nothing to compare with.
    assert_eq!(body["data"]["attributes"]["total"]["value"], "120", "{body}");
    assert_eq!(body["data"]["attributes"]["total"]["previous"], Value::Null, "{body}");
    assert_eq!(
        body["data"]["attributes"]["dimensions"][0]["values"][0]["value"], "120",
        "{body}"
    );
    h.bind(Some(t.b));
    let (_, body) = h.call(Method::GET, &results, None).await;
    assert_eq!(body["data"]["attributes"]["total"]["value"], "1000", "{body}");
}
