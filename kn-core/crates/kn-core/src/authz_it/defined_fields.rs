//! R39 and R40 use the signed routes and the workers of the actual core process.

use super::*;

const RUNS: &str = "defined-value-revalidations";
const RESULTS: &str = "defined-value-revalidation-results";
const SETS: &str = "field-definition-sets";

async fn request(h: &Harness, method: Method, path: &str, body: Option<Value>, status: StatusCode) -> Value {
    let (actual, response) = h.call(method, &api_path(&h.b, path), &h.b, Some(h.b.admin), body).await;
    assert_eq!(actual, status, "{path}: {response}");
    response
}

async fn create(h: &Harness, collection: &str, attributes: Value, relationships: Value) -> String {
    let document = json!({"data": {"type": collection, "attributes": attributes, "relationships": relationships}});
    resource_id(&request(h, Method::POST, collection, Some(document), StatusCode::CREATED).await)
}

async fn workers(h: &Harness, mode: &str) -> String {
    let document = definition(
        "workers",
        json!([
            {"name": "title", "type": "STRING"},
            {"name": "country", "type": "STRING"}
        ]),
    );
    let result = request(
        h,
        Method::POST,
        "collection-definitions",
        Some(document),
        StatusCode::CREATED,
    )
    .await;
    let collection = &result["data"]["relationships"]["collection"]["data"]["id"];
    create(
        h,
        "fields",
        json!({"name": "details", "displayName": "Details", "fieldType": "DEFINED_VALUES",
            "fieldTypeConfig": {"select": {"country": "country"}, "revalidate": mode}}),
        json!({"collectionId": {"data": {"type": "collections", "id": collection}}}),
    )
    .await
}

async fn publish(h: &Harness, field: &str, start: &str, vat_required: bool) -> String {
    let id = create(
        h,
        SETS,
        json!({"effectiveFrom": start, "selector": {"country": "DE"}}),
        json!({"field": {"data": {"type": "fields", "id": field}}}),
    )
    .await;
    for (key, required) in [("taxId", true), ("vat", vat_required)] {
        create(
            h,
            "field-definitions",
            json!({"key": key, "label": key, "itemType": "STRING", "required": required}),
            json!({"set": {"data": {"type": SETS, "id": id}}}),
        )
        .await;
    }
    request(
        h,
        Method::POST,
        &format!("{SETS}/{id}/_publish"),
        Some(json!({})),
        StatusCode::OK,
    )
    .await;
    id
}

async fn end(h: &Harness, id: &str) {
    let (status, body) = h
        .patch(&h.b, h.b.admin, SETS, id, json!({"effectiveTo": "2022-01-01"}))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

async fn worker(h: &Harness, name: &str, values: Value) -> String {
    create(
        h,
        "workers",
        json!({"title": name, "country": "DE", "details": {"values": values}}),
        json!({}),
    )
    .await
}

async fn pinned_set(h: &Harness, record: &str) -> Value {
    let row = request(h, Method::GET, &format!("workers/{record}"), None, StatusCode::OK).await;
    attributes(&row)["details"]["set"].clone()
}

async fn revalidate(h: &Harness, dry_run: bool) -> Value {
    let document = json!({"data": {"type": RUNS, "attributes": {
        "collection": "workers", "field": "details", "dryRun": dry_run}}});
    let started = request(h, Method::POST, RUNS, Some(document), StatusCode::ACCEPTED).await;
    assert_eq!(attributes(&started)["status"], "QUEUED", "{started}");
    let path = format!("{RUNS}/{}", resource_id(&started));
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    loop {
        let body = request(h, Method::GET, &path, None, StatusCode::OK).await;
        match attributes(&body)["status"].as_str() {
            Some("SUCCEEDED") => return body,
            Some("QUEUED" | "RUNNING") if tokio::time::Instant::now() < deadline => {
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            _ => panic!("revalidation did not succeed: {body}"),
        }
    }
}

/// A dry run counts without writing and a real run re-pins passes and reports failures.
#[sqlx::test(migrations = false)]
async fn revalidation_moves_passes_and_lists_failures(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let field = workers(&h, "manual").await;
    let v1 = publish(&h, &field, "2020-01-01", false).await;
    let ok = worker(&h, "a", json!({"taxId": "X1", "vat": "V"})).await;
    let bad = worker(&h, "b", json!({"taxId": "X2"})).await;
    end(&h, &v1).await;
    let v2 = publish(&h, &field, "2022-01-02", true).await;
    let dry = revalidate(&h, true).await;
    assert_eq!(dry["meta"]["pass"], 1, "{dry}");
    assert_eq!(dry["meta"]["fail"], 1, "{dry}");
    assert_eq!(pinned_set(&h, &ok).await, v1);
    let log = request(&h, Method::GET, RESULTS, None, StatusCode::OK).await;
    assert_eq!(log["data"], json!([]), "dry run recorded a failure: {log}");

    let real = revalidate(&h, false).await;
    assert_eq!(real["meta"]["failures"][0]["record"], bad, "{real}");
    assert_eq!(pinned_set(&h, &ok).await, v2);
    assert_eq!(pinned_set(&h, &bad).await, v1);
    let log = request(&h, Method::GET, RESULTS, None, StatusCode::OK).await;
    let rows = log["data"].as_array().unwrap();
    assert_eq!(rows.len(), 1, "{log}");
    let failure = &rows[0]["attributes"];
    assert_eq!(failure["record"], bad);
    assert_eq!(failure["fromSet"], v1);
    assert_eq!(failure["toSet"], v2);
    assert_eq!(failure["errors"][0]["status"], "400");
    request(
        &h,
        Method::POST,
        RESULTS,
        Some(json!({"data": {"type": RESULTS, "attributes": {"run": "x"}}})),
        StatusCode::FORBIDDEN,
    )
    .await;
    h.running.stop().await;
}

/// Publishing with onPublish queues a real worker, which re-pins the record.
#[sqlx::test(migrations = false)]
async fn on_publish_revalidates_the_records(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let field = workers(&h, "onPublish").await;
    let v1 = publish(&h, &field, "2020-01-01", false).await;
    let worker = worker(&h, "a", json!({"taxId": "X1"})).await;
    end(&h, &v1).await;
    assert_eq!(pinned_set(&h, &worker).await, v1);
    let v2 = publish(&h, &field, "2022-01-02", false).await;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    loop {
        let pinned = pinned_set(&h, &worker).await;
        if pinned == v2 {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "published {v2} but the record still uses {pinned}"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    h.running.stop().await;
}
