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

async fn audited(h: &Harness, event_type: &str, expected: usize) -> Vec<Value> {
    let mut last = Vec::new();
    for _ in 0..100 {
        let mut admin = h.tdb.admin().await;
        last = sqlx::query_scalar(
            "SELECT details FROM audit_event WHERE tenant_id = $1 AND event_type = $2 ORDER BY occurred_at, id",
        )
        .bind(h.b.uuid())
        .bind(event_type)
        .fetch_all(&mut admin)
        .await
        .unwrap();
        if last.len() >= expected {
            return last;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("{event_type}: {} of {expected}: {last:?}", last.len());
}

/// R6, R7: a bad spec fails the save at its member; a good one is audited without a selector.
#[sqlx::test(migrations = false)]
async fn a_spec_is_checked_and_audited(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (status, body) = h
        .post(
            &h.b,
            h.b.admin,
            SPECS,
            json!({"name": "bad", "records": [{"collection": "invoices", "id": {"param": "missing"}}]}),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(code(&body), "snapshotSpec");
    spec(&h, "good", json!({"settings": [{"key": "snapshots.max-items"}]})).await;
    let details = audited(&h, "snapshot-spec.changed", 1).await;
    assert_eq!(details[0]["spec"], "good");
    assert_eq!(details[0]["change"], "created");
}

/// R24: a capture is audited with the digest and counts, no values.
#[sqlx::test(migrations = false)]
async fn a_capture_is_audited_without_values(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let record = invoice(&h).await;
    let first = pinned(&h, "inputs", &record).await;
    let details = audited(&h, "data-snapshot.captured", 1).await;
    assert_eq!(details[0]["digest"], first["meta"]["digest"]);
    assert_eq!(details[0]["records"], 1);
    assert!(!details[0].to_string().contains("2026-1"));
}

/// R17: content is judged by current policy; a record the viewer can no longer read withdraws it.
#[sqlx::test(migrations = false)]
async fn content_is_withheld_when_a_record_is_gone(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let record = invoice(&h).await;
    let first = pinned(&h, "inputs", &record).await;
    let id = first["data"]["id"].as_str().unwrap().to_owned();
    let (status, body) = h.delete(&h.b, h.b.admin, "invoices", &record).await;
    assert!(status.is_success(), "{status} {body}");
    let (status, one) = h.get(&path(&h, &format!("/{id}")), &h.b, h.b.admin).await;
    assert_eq!(status, StatusCode::OK, "{one}");
    assert_eq!(one["meta"]["contentWithheld"], true);
    assert!(one["data"]["attributes"].get("items").is_none());
    for tail in ["/items", "/_verify", "/_diff"] {
        let (status, body) = h.get(&path(&h, &format!("/{id}{tail}")), &h.b, h.b.admin).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{tail} {body}");
        assert_eq!(code(&body), "SNAPSHOT_CONTENT_WITHHELD");
    }
}

/// R20, R21: retention deletes an expired snapshot that nothing references and leaves a held one.
#[sqlx::test(migrations = false)]
async fn retention_is_bounded_and_respects_a_hold(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    h.off_the_clock(&["snapshots-retention"]).await;
    let record = invoice(&h).await;
    let first = pinned(&h, "inputs", &record).await;
    let (_, second) = capture(&h, h.b.admin, "inputs", json!({"invoice": record})).await;
    let kept = first["data"]["id"].as_str().unwrap().to_owned();
    let gone = second["data"]["id"].as_str().unwrap().to_owned();
    let mut admin = h.tdb.admin().await;
    sqlx::query("UPDATE data_snapshot SET retain_until = now() - interval '1 day' WHERE tenant_id = $1")
        .bind(h.b.uuid())
        .execute(&mut admin)
        .await
        .unwrap();
    // A user collection with a LOOKUP to snapshots holds the first one (R21, R26).
    let fields = json!([{"name": "title", "type": "STRING"}, {"name": "inputs", "type": "LOOKUP", "reference": {"collection": "data-snapshots"}}]);
    let (status, body) = h
        .call(
            Method::POST,
            &definitions_path(&h.b, None),
            &h.b,
            Some(h.b.admin),
            Some(definition("runs", fields)),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let row = json!({"data": {"type": "runs", "attributes": {},
        "relationships": {"inputs": {"data": {"type": "data-snapshots", "id": kept}}}}});
    let (status, body) = h
        .call(Method::POST, &api_path(&h.b, "runs"), &h.b, Some(h.b.admin), Some(row))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let handler = crate::data_snapshots::retention::SnapshotsRetention::new(
        h.db.clone(),
        crate::settings::over(&h.db, &TenantRegistry::new(h.db.clone())),
        h.emitter.clone(),
    );
    let scope = h.scope(&h.b).await;
    let out = handler.sweep(&scope).await.unwrap();
    assert_eq!(out.output["deleted"], 1, "{}", out.output);
    let (status, _) = h.get(&path(&h, &format!("/{gone}")), &h.b, h.b.admin).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = h.get(&path(&h, &format!("/{kept}")), &h.b, h.b.admin).await;
    assert_eq!(status, StatusCode::OK);
}

/// R27: redaction takes the value out and keeps the key and digest; `_verify` still agrees.
#[sqlx::test(migrations = false)]
async fn a_redacted_item_keeps_its_key_and_digest(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let record = invoice(&h).await;
    let first = pinned(&h, "inputs", &record).await;
    let id = first["data"]["id"].as_str().unwrap().to_owned();
    let scope = h.scope(&h.b).await;
    let mut tx =
        h.db.begin_tenant(&scope, kn_db::NodeBinding::root("test:redact"))
            .await
            .unwrap();
    let n = crate::data_snapshots::redact(&mut tx, "invoices", record.parse().unwrap())
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(n, 1);
    let (_, verified) = h.get(&path(&h, &format!("/{id}/_verify")), &h.b, h.b.admin).await;
    assert_eq!(verified["data"]["attributes"]["matches"], true, "{verified}");
    assert_eq!(verified["data"]["attributes"]["redacted"], 1);
}

/// R12: a protected field holds no value in an item, the record still appears with its key, and a
/// record names its data version where history is on.
#[sqlx::test(migrations = false)]
async fn a_protected_field_holds_no_value(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let fields = json!([
        {"name": "title", "type": "STRING"},
        {"name": "taxId", "type": "STRING", "encrypted": true},
    ]);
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
            json!({"title": "Acme", "taxId": "NL-SECRET-1"}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let record = body["data"]["id"].as_str().unwrap().to_owned();
    spec(
        &h,
        "inputs",
        json!({"records": [{"collection": "invoices", "id": record}]}),
    )
    .await;
    let (status, made) = capture(&h, h.b.admin, "inputs", json!({})).await;
    assert_eq!(status, StatusCode::CREATED, "{made}");
    let id = made["data"]["id"].as_str().unwrap();
    let (status, one) = h.get(&path(&h, &format!("/{id}")), &h.b, h.b.admin).await;
    assert_eq!(status, StatusCode::OK, "{one}");
    assert!(!one.to_string().contains("NL-SECRET-1"), "{one}");
    let items = one["data"]["attributes"]["items"].as_array().unwrap();
    assert_eq!(items.len(), 1, "{one}");
    assert_eq!(items[0]["value"]["title"], "Acme", "{one}");
    assert!(items[0]["value"].get("taxId").is_none(), "{one}");
    assert_eq!(items[0]["key"]["id"], json!(record), "{one}");
}

/// R25: a generation naming a snapshot the caller cannot see is `404` before any render; one it
/// may read goes on (here to the renderer that has not compiled, `503`); a stored document serves
/// the `snapshot` relationship and `snapshotDigest`, and holds its snapshot against a delete.
#[sqlx::test(migrations = false)]
async fn a_document_names_its_snapshot(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (record, document) = super::documents::stored_invoice(&h).await;
    super::documents::template(&h, "invoice", true).await;
    let made = pinned(&h, "inputs", &record).await;
    let snapshot = made["data"]["id"].as_str().unwrap().to_owned();
    let digest = made["meta"]["digest"].as_str().unwrap().to_owned();
    let documents = api_path(&h.b, "documents");
    let body = |id: &str| {
        json!({"data": {"type": "documents",
            "attributes": {"template": "invoice", "collection": "invoices", "record": record},
            "relationships": {"snapshot": {"data": {"type": "data-snapshots", "id": id}}}}})
    };

    let (status, answer) = h
        .call(
            Method::POST,
            &documents,
            &h.b,
            Some(h.b.admin),
            Some(body(&Uuid::now_v7().to_string())),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{answer}");
    let (status, answer) = h
        .call(Method::POST, &documents, &h.b, Some(h.b.admin), Some(body(&snapshot)))
        .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{answer}");

    let mut admin = h.tdb.admin().await;
    sqlx::query("UPDATE document SET snapshot_id = $2, snapshot_digest = $3 WHERE id = $1")
        .bind(document)
        .bind(snapshot.parse::<Uuid>().unwrap())
        .bind(&digest)
        .execute(&mut admin)
        .await
        .unwrap();
    let (status, one) = h
        .get(&api_path(&h.b, &format!("documents/{document}")), &h.b, h.b.admin)
        .await;
    assert_eq!(status, StatusCode::OK, "{one}");
    assert_eq!(one["data"]["attributes"]["snapshotDigest"], json!(digest));
    assert_eq!(one["data"]["relationships"]["snapshot"]["data"]["id"], json!(snapshot));

    sqlx::query("UPDATE data_snapshot SET captured_at = captured_at - interval '3 days' WHERE id = $1")
        .bind(snapshot.parse::<Uuid>().unwrap())
        .execute(&mut admin)
        .await
        .unwrap();
    let (status, answer) = h
        .call(
            Method::DELETE,
            &path(&h, &format!("/{snapshot}")),
            &h.b,
            Some(h.b.admin),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{answer}");
    assert_eq!(code(&answer), "IN_USE");
}

/// R30: a snapshot is what its spec said when it was captured. Changing the spec afterwards
/// leaves the stored items and digest alone; the next capture follows the new spec.
#[sqlx::test(migrations = false)]
async fn a_changed_spec_leaves_a_stored_snapshot_alone(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let record = invoice(&h).await;
    let first = pinned(&h, "inputs", &record).await;
    let id = first["data"]["id"].as_str().unwrap().to_owned();
    assert_eq!(first["data"]["attributes"]["itemCount"], 2);

    let (status, specs) = h.get(&api_path(&h.b, SPECS), &h.b, h.b.admin).await;
    assert_eq!(status, StatusCode::OK, "{specs}");
    let spec_id = specs["data"][0]["id"].as_str().unwrap().to_owned();
    let (status, body) = h.patch(&h.b, h.b.admin, SPECS, &spec_id, json!({"settings": []})).await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let (status, one) = h.get(&path(&h, &format!("/{id}")), &h.b, h.b.admin).await;
    assert_eq!(status, StatusCode::OK, "{one}");
    assert_eq!(one["data"]["attributes"]["itemCount"], 2, "{one}");
    let (status, verified) = h.get(&path(&h, &format!("/{id}/_verify")), &h.b, h.b.admin).await;
    assert_eq!(status, StatusCode::OK, "{verified}");
    assert_eq!(verified["data"]["attributes"]["matches"], true);

    let (status, later) = capture(&h, h.b.admin, "inputs", json!({"invoice": record})).await;
    assert_eq!(status, StatusCode::CREATED, "{later}");
    assert_eq!(later["data"]["attributes"]["itemCount"], 1, "{later}");
}
