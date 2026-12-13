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

/// `accounts` and `orders` (`amount`, `closed`, the lookup `account`), and the metric
/// `order-amount` with the dimension `account`.
async fn orders(h: &Harness) {
    h.define(
        "accounts",
        Some("name"),
        json!([{"name": "name", "type": "STRING"}]),
        true,
    )
    .await;
    h.define(
        "orders",
        Some("name"),
        json!([
            {"name": "name", "type": "STRING"},
            {"name": "amount", "type": "INTEGER"},
            {"name": "closed", "type": "DATETIME"},
            {"name": "account", "type": "LOOKUP", "reference": {"collection": "accounts"}}
        ]),
        true,
    )
    .await;
    h.system_write(
        METRICS,
        None,
        json!({
            "name": "order-amount",
            "displayName": "Order amount",
            "collection": "orders",
            "measure": {"kind": "sum", "field": "amount"},
            "timeField": "closed",
            "dimensions": [{"field": "account"}],
            "goodDirection": "up",
            "defaultRange": "30d",
            "active": true
        }),
    )
    .await;
}

/// Kn-dev spec p9/05 R10: a dimension's reference label is read under the target's scope at the
/// caller's binding; a target out of reach keeps its id as the label, as a hidden one does.
#[sqlx::test(migrations = false)]
async fn out_of_reach_label_is_the_id(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    orders(&h).await;
    let t = h.tree().await;
    let acme = h.at("accounts", t.a1, json!({"name": "acme"})).await;
    h.at_linked(
        "orders",
        t.a,
        json!({"name": "o", "amount": 7, "closed": "2026-01-15T00:00:00Z"}),
        &[("account", "accounts", Some(&acme))],
    )
    .await;
    let results = format!("metric-definitions/order-amount/results?{JANUARY}&groupBy=account");
    let label = async |node: Option<Uuid>| -> (Value, Value) {
        h.bind(node);
        let (status, body) = h.call(Method::GET, &results, None).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let group = &body["data"]["attributes"]["groups"][0];
        assert_eq!(group["key"]["account"], json!(acme), "{body}");
        (group["label"]["account"].clone(), group["value"].clone())
    };
    assert_eq!(label(None).await, (json!("acme"), json!("7")));
    assert_eq!(
        label(Some(t.a)).await,
        (json!("acme"), json!("7")),
        "A reads A1's account"
    );
    // A1 moves under B: the account leaves A's reach; the order stays at A.
    h.system_update(core_org_tree::NODES, t.a1, json!({"parent": t.b.to_string()}), false)
        .await;
    assert_eq!(label(Some(t.a)).await, (json!(acme), json!("7")));
    assert_eq!(label(None).await, (json!("acme"), json!("7")));
}

/// Kn-dev spec p9/05 R11: the definitions are decided at the caller's binding: at a node a
/// readable metric is listed and answered as at the root (no base filter); one over a collection
/// the caller does not read is neither, at the node as at the root.
#[sqlx::test(migrations = false)]
async fn definitions_decided_at_the_binding(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    deals(&h).await;
    let t = h.tree().await;
    let (_, at_root) = h.call(Method::GET, "metric-definitions/deal-amount", None).await;
    let (_, list_at_root) = h.call(Method::GET, "metric-definitions", None).await;
    h.bind(Some(t.a1));
    let (status, one) = h.call(Method::GET, "metric-definitions/deal-amount", None).await;
    assert_eq!(status, StatusCode::OK, "{one}");
    assert_eq!(one["data"], at_root["data"], "{one}");
    assert!(one["data"]["attributes"].get("filter").is_none(), "{one}");
    let (status, list) = h.call(Method::GET, "metric-definitions", None).await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(list["data"], list_at_root["data"], "{list}");
    h.deny("deals");
    let (status, list) = h.call(Method::GET, "metric-definitions", None).await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(list["data"], json!([]), "{list}");
    let (status, body) = h.call(Method::GET, "metric-definitions/deal-amount", None).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(code(&body), "METRIC_NOT_FOUND", "{body}");
}
