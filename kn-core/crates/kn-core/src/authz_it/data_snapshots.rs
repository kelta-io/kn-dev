//! Kn-dev spec p10/07 through the real router: capture, read, verify, compare, immutability,
//! visibility and retention (the rules of §6's map that need a database).

use super::*;

const SPECS: &str = "snapshot-specs";

fn path(h: &Harness, rest: &str) -> String {
    api_path(&h.b, &format!("data-snapshots{rest}"))
}

/// `invoices` with one record; its id.
async fn invoice(h: &Harness) -> String {
    let fields = json!([{"name": "title", "type": "STRING"}, {"name": "number", "type": "STRING"}]);
    let (status, body) = h
        .call(
            Method::POST,
            &definitions_path(&h.b, None),
            &h.b,
            Some(h.b.admin),
            Some(definition("invoices", fields)),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, body) = h
        .post(
            &h.b,
            h.b.admin,
            "invoices",
            json!({"title": "Acme", "number": "2026-1"}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    body["data"]["id"].as_str().unwrap().to_owned()
}

async fn spec(h: &Harness, name: &str, attributes: Value) {
    let mut attributes = attributes;
    attributes["name"] = json!(name);
    let (status, body) = h.post(&h.b, h.b.admin, SPECS, attributes).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}

fn capture_body(spec: &str, params: Value) -> Value {
    json!({"data": {"type": "data-snapshots", "attributes": {"spec": spec, "params": params}}})
}

async fn capture(h: &Harness, user: Uuid, spec: &str, params: Value) -> (StatusCode, Value) {
    h.call(
        Method::POST,
        &path(h, ""),
        &h.b,
        Some(user),
        Some(capture_body(spec, params)),
    )
    .await
}

async fn pinned(h: &Harness, name: &str, record: &str) -> Value {
    spec(
        h,
        name,
        json!({
            "params": [{"name": "invoice", "type": "uuid", "required": true}],
            "settings": [{"key": "snapshots.max-items"}],
            "records": [{"collection": "invoices", "id": {"param": "invoice"}}],
        }),
    )
    .await;
    let (status, body) = capture(h, h.b.admin, name, json!({"invoice": record})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    body
}

/// R8-R13, R15, R18, R19: a capture pins a setting and a record; the same inputs give the same
/// digest; `_verify` agrees; a change shows in `_diff` against live and against a later capture.
#[sqlx::test(migrations = false)]
async fn capture_reads_verifies_and_compares(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let record = invoice(&h).await;
    let first = pinned(&h, "inputs", &record).await;
    let id = first["data"]["id"].as_str().unwrap().to_owned();
    let digest = first["meta"]["digest"].as_str().unwrap().to_owned();
    assert!(digest.starts_with("sha256:"), "{first}");
    assert_eq!(first["data"]["attributes"]["itemCount"], 2);

    let (status, one) = h.get(&path(&h, &format!("/{id}")), &h.b, h.b.admin).await;
    assert_eq!(status, StatusCode::OK, "{one}");
    let items = one["data"]["attributes"]["items"].as_array().unwrap();
    assert_eq!(items.len(), 2, "{one}");
    assert!(
        items
            .iter()
            .any(|i| i["kind"] == "record" && i["value"]["number"] == "2026-1")
    );

    // The same inputs, a second capture: the same digest (R13).
    let (status, again) = capture(&h, h.b.admin, "inputs", json!({"invoice": record})).await;
    assert_eq!(status, StatusCode::CREATED, "{again}");
    assert_eq!(again["meta"]["digest"], json!(digest));

    let (status, verified) = h.get(&path(&h, &format!("/{id}/_verify")), &h.b, h.b.admin).await;
    assert_eq!(status, StatusCode::OK, "{verified}");
    assert_eq!(verified["data"]["attributes"]["matches"], true);

    let (status, same) = h.get(&path(&h, &format!("/{id}/_diff")), &h.b, h.b.admin).await;
    assert_eq!(status, StatusCode::OK, "{same}");
    assert_eq!(same["meta"]["identical"], true);
    assert_eq!(same["meta"]["against"], "live");

    // The record changes: live differs, a new capture differs in digest.
    let (status, body) = h
        .patch(&h.b, h.b.admin, "invoices", &record, json!({"number": "2026-2"}))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (_, drift) = h.get(&path(&h, &format!("/{id}/_diff")), &h.b, h.b.admin).await;
    assert_eq!(drift["meta"]["identical"], false, "{drift}");
    let changed = drift["data"]["attributes"]["changed"]
        .as_array()
        .or_else(|| drift["data"]["changed"].as_array())
        .unwrap();
    assert_eq!(changed.len(), 1, "{drift}");
    let (_, later) = capture(&h, h.b.admin, "inputs", json!({"invoice": record})).await;
    assert_ne!(later["meta"]["digest"], json!(digest));
    let other = later["data"]["id"].as_str().unwrap();
    let (status, pair) = h
        .get(&path(&h, &format!("/{id}/_diff?withSnapshot={other}")), &h.b, h.b.admin)
        .await;
    assert_eq!(status, StatusCode::OK, "{pair}");
    assert_eq!(pair["meta"]["identical"], false);
}

/// R9: the refusals, in order, with nothing written.
#[sqlx::test(migrations = false)]
async fn capture_refusals(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let record = invoice(&h).await;
    pinned(&h, "inputs", &record).await;
    let (status, body) = capture(&h, h.b.admin, "nope", json!({})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let (status, body) = capture(&h, h.b.admin, "inputs", json!({})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    // A record the caller cannot read is not a gap in the pin (R10).
    let (status, body) = capture(&h, h.b.admin, "inputs", json!({"invoice": Uuid::now_v7().to_string()})).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(code(&body), "SNAPSHOT_ITEM_HIDDEN");
    let count = h
        .count("SELECT count(*) FROM data_snapshot WHERE tenant_id = $1", &h.b)
        .await;
    assert_eq!(count, 1);
}

/// R14: `PATCH` is refused and a young snapshot is not deleted.
#[sqlx::test(migrations = false)]
async fn a_snapshot_never_changes(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let record = invoice(&h).await;
    let first = pinned(&h, "inputs", &record).await;
    let id = first["data"]["id"].as_str().unwrap();
    let (status, body) = h
        .call(
            Method::PATCH,
            &path(&h, &format!("/{id}")),
            &h.b,
            Some(h.b.admin),
            Some(json!({"data": {"type": "data-snapshots", "id": id, "attributes": {"label": "x"}}})),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    let (status, body) = h
        .call(
            Method::DELETE,
            &path(&h, &format!("/{id}")),
            &h.b,
            Some(h.b.admin),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
}

/// R16: a stranger's `404`; R18: content that no longer matches its digest fails `_verify`.
#[sqlx::test(migrations = false)]
async fn visibility_and_tampering(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let record = invoice(&h).await;
    let first = pinned(&h, "inputs", &record).await;
    let id = first["data"]["id"].as_str().unwrap().to_owned();
    let stranger = h.user(&h.b, "stranger@example.test", "Standard User").await;
    let (status, _) = h.get(&path(&h, &format!("/{id}")), &h.b, stranger).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, list) = h.get(&path(&h, ""), &h.b, stranger).await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert!(list["data"].as_array().unwrap().is_empty());

    let mut admin = h.tdb.admin().await;
    sqlx::query("UPDATE data_snapshot_item SET value = '{\"number\": \"forged\"}'::jsonb WHERE kind = 'record'")
        .execute(&mut admin)
        .await
        .unwrap();
    let (status, verified) = h.get(&path(&h, &format!("/{id}/_verify")), &h.b, h.b.admin).await;
    assert_eq!(status, StatusCode::OK, "{verified}");
    assert_eq!(verified["data"]["attributes"]["matches"], false, "{verified}");
}
