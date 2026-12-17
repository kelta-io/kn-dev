//! Integration tests of slice p2/30 (spec p2/30 § 6): record history through the record routes on
//! a migrated database. The access stage is the test gate's; the store, the transactions and the
//! SQL are the real ones. `acceptance/authz/tests/record-history.spec.ts` covers the same routes
//! behind the real gate, on a stack.

use std::collections::BTreeSet;

use core_metadata::actor::PlatformWriter;
use core_metadata::{Request, Written};
use core_query::Resolved;

use super::*;

/// A tracked `gadgets`: returns the collection row's id.
pub(super) async fn tracked(h: &Harness, fields: Value) -> Uuid {
    let id = h.define("gadgets", Some("name"), fields, true).await;
    h.system_update(COLLECTIONS, id, json!({"trackHistory": true}), true)
        .await;
    id
}

pub(super) fn fields() -> Value {
    json!([
        {"name": "name", "type": "STRING", "required": true},
        {"name": "size", "type": "INTEGER"},
        {"name": "note", "type": "STRING"},
    ])
}

async fn field_id(h: &Harness, collection: Uuid, name: &str) -> Uuid {
    let mut admin = h.tdb.admin().await;
    sqlx::query_scalar("SELECT id FROM field WHERE collection_id = $1 AND name = $2")
        .bind(collection)
        .bind(name)
        .fetch_one(&mut admin)
        .await
        .unwrap()
}

async fn stored_rows(h: &Harness, record: &str) -> Vec<(i32, String, Value, Value)> {
    let mut admin = h.tdb.admin().await;
    sqlx::query_as(
        "SELECT version_number, change_source, changed_fields, snapshot FROM data_record_version \
         WHERE record_id = $1 ORDER BY version_number",
    )
    .bind(crate::testing::parse_any(record).unwrap())
    .fetch_all(&mut admin)
    .await
    .unwrap()
}

async fn version_count(h: &Harness, collection: Uuid) -> i64 {
    let mut admin = h.tdb.admin().await;
    sqlx::query_scalar("SELECT count(*) FROM data_record_version WHERE collection_id = $1")
        .bind(collection)
        .fetch_one(&mut admin)
        .await
        .unwrap()
}

async fn resolved(h: &Harness, tx: &mut TenantTx<'_>, name: &str) -> Resolved {
    h.engine
        .resolve(tx, name, Fresh::Database { lock: false })
        .await
        .unwrap()
}

/// A write through the pipeline as `actor`, committed.
async fn write_as(h: &Harness, actor: &Actor, name: &str, body: Value) -> Written {
    let mut tx =
        h.db.begin_tenant(&h.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let collection = resolved(h, &mut tx, name).await.collection;
    let request = Request::testing(actor, None, None);
    let mut written = h
        .pipeline
        .create(&mut Tx::Tenant(&mut tx), &request, &collection, record(body))
        .await
        .unwrap();
    let pending = std::mem::take(&mut written.pending);
    h.commit(tx, pending, false).await;
    written
}

const SENTINEL: &str = "p230-sentinel-value";

/// A tracked `gadgets` with an encrypted `note`, an encrypted currency `price` (and its companion)
/// and a tenant `secret` `token`: returns the collection row's id.
async fn sealed(h: &Harness) -> Uuid {
    tracked(
        h,
        json!([
            {"name": "name", "type": "STRING", "required": true},
            {"name": "size", "type": "INTEGER"},
            {"name": "note", "type": "STRING", "encrypted": true},
            {"name": "price", "type": "RATE", "encrypted": true},
            {"name": "token", "type": "STRING", "classification": "secret"},
        ]),
    )
    .await
}

/// Every stored row of `record` as text.
async fn stored_text(h: &Harness, record: &str) -> Vec<String> {
    let mut admin = h.tdb.admin().await;
    sqlx::query_scalar("SELECT snapshot::text || changed_fields::text FROM data_record_version WHERE record_id = $1")
        .bind(crate::testing::parse_any(record).unwrap())
        .fetch_all(&mut admin)
        .await
        .unwrap()
}

/// The newest version's `changedFields` and `snapshot` attributes, as served.
async fn newest(h: &Harness, record: &str) -> (Vec<String>, Value) {
    let (status, body) = h.call(Method::GET, &format!("gadgets/{record}/_history"), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let attributes = &body["data"][0]["attributes"];
    let changed = attributes["changedFields"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_owned())
        .collect();
    (changed, attributes["snapshot"].clone())
}

/// C8: no encrypted or secret value is stored in a version, on create, update or delete (a
/// sentinel search of the rows), and none is served.
#[sqlx::test(migrations = false)]
async fn encrypted_value_is_never_stored(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    sealed(&h).await;
    let created = h
        .create(
            "gadgets",
            json!({"name": "one", "note": SENTINEL, "token": SENTINEL,
                   "price": "12.50"}),
        )
        .await;
    let record = id(&created);
    let path = format!("gadgets/{record}");
    let update = document(json!({"note": format!("{SENTINEL}-2"), "token": format!("{SENTINEL}-2"), "size": 2}));
    let (status, body) = h.call(Method::PATCH, &path, Some(update)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = h.call(Method::DELETE, &path, None).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let rows = stored_text(&h, &record).await;
    assert_eq!(rows.len(), 3, "{rows:?}");
    for row in rows {
        assert!(
            !row.contains(SENTINEL) && !row.contains("12.5") && !row.contains("EUR"),
            "{row}"
        );
    }
    let (status, body) = h.call(Method::GET, "gadgets/_history", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(!body.to_string().contains(SENTINEL), "{body}");
}

/// C8: an encrypted field is listed when the write supplied it, compared with nothing, and has no
/// value; an update that omits it does not list it. A tenant secret is never listed, so an update
/// of a secret alone writes no version.
#[sqlx::test(migrations = false)]
async fn an_encrypted_field_is_listed_only_when_supplied(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    sealed(&h).await;
    let created = h
        .create(
            "gadgets",
            json!({"name": "one", "note": SENTINEL, "token": SENTINEL,
                   "price": "12.50"}),
        )
        .await;
    let record = id(&created);
    let path = format!("gadgets/{record}");
    let (changed, snapshot) = newest(&h, &record).await;
    for name in ["name", "note", "price"] {
        assert!(changed.contains(&name.to_owned()), "{name}: {changed:?}");
    }
    assert!(!changed.contains(&"token".to_owned()), "{changed:?}");
    for name in ["note", "price", "token"] {
        assert!(snapshot.get(name).is_none(), "{name}: {snapshot}");
    }
    assert_eq!(snapshot["name"], "one");

    // Omitted: not listed.
    let (status, body) = h.call(Method::PATCH, &path, Some(document(json!({"size": 4})))).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (changed, _) = newest(&h, &record).await;
    assert_eq!(changed, ["size"]);

    // The same value again: listed, and a version is written.
    let (status, body) = h
        .call(Method::PATCH, &path, Some(document(json!({"note": SENTINEL}))))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (changed, snapshot) = newest(&h, &record).await;
    assert_eq!(changed, ["note"]);
    assert!(snapshot.get("note").is_none(), "{snapshot}");
    assert_eq!(stored_rows(&h, &record).await.len(), 3);

    // A secret alone: no version.
    let (status, body) = h
        .call(Method::PATCH, &path, Some(document(json!({"token": "other"}))))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(stored_rows(&h, &record).await.len(), 3);

    // A null on create is not listed.
    let created = h.create("gadgets", json!({"name": "two", "note": null})).await;
    let (changed, _) = newest(&h, &id(&created)).await;
    assert_eq!(changed, ["name"]);
}

/// R2, R3, R5, R10, C13: a create, an update and a delete each write a version with a full
/// snapshot, newest first and paged; a no-op update writes none.
#[sqlx::test(migrations = false)]
async fn each_write_is_one_version_newest_first(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    tracked(&h, fields()).await;
    let record = id(&h.create("gadgets", json!({"name": "one", "note": "old"})).await);
    let path = format!("gadgets/{record}");
    h.call(Method::PATCH, &path, Some(document(json!({"name": "two"}))))
        .await;
    h.call(Method::PATCH, &path, Some(document(json!({"name": "two"}))))
        .await;
    h.call(Method::DELETE, &path, None).await;

    let (status, body) = h.call(Method::GET, &format!("{path}/_history"), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(versions(&body), [3, 2, 1]);
    let row = |n: usize| &body["data"][n]["attributes"];
    assert_eq!(row(0)["changeType"], "DELETED");
    assert_eq!(row(0)["changedFields"], json!([]));
    assert_eq!(row(0)["changeSource"], "API");
    assert_eq!(row(1)["changedFields"], json!(["name"]));
    assert_eq!(row(1)["snapshot"]["name"], "two");
    assert_eq!(row(1)["snapshot"]["note"], "old");
    assert_eq!(row(2)["changeType"], "CREATED");
    let mut created = row(2)["changedFields"].as_array().unwrap().clone();
    created.sort_by_key(ToString::to_string);
    assert_eq!(created, [json!("name"), json!("note")]);
    assert_eq!(body["meta"]["page"]["total"], 3);

    let (status, body) = h
        .call(
            Method::GET,
            &format!("{path}/_history?page[size]=1&page[number]=2"),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(versions(&body), [2]);
    assert!(body["links"]["next"].as_str().unwrap().contains("_history"), "{body}");
    h.stop().await;
}

/// C13: a config collection's history pages too, and an empty page of it is no `404`.
#[sqlx::test(migrations = false)]
async fn config_history_pages(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let defined = h.define("gadgets", Some("name"), gadget_fields(), true).await;
    let path = format!("collections/{defined}");
    h.call(Method::PATCH, &path, Some(document(json!({"displayName": "v2"}))))
        .await;
    let (status, body) = h
        .call(Method::GET, &format!("{path}/_history?page[size]=1"), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(versions(&body).len(), 1);
    let total = body["meta"]["page"]["total"].as_u64().unwrap();
    assert!(total >= 2, "{body}");
    let (status, body) = h
        .call(
            Method::GET,
            &format!("{path}/_history?page[size]=1&page[number]=99"),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(versions(&body).len(), 0);
    h.stop().await;
}

/// R1, R7, Read step 3: tracking off writes nothing and keeps what exists; an untracked live row
/// answers an empty list, and a record older than tracking starts at `UPDATED`.
#[sqlx::test(migrations = false)]
async fn tracking_off_keeps_versions(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let collection = h.define("gadgets", Some("name"), fields(), true).await;
    let older = id(&h.create("gadgets", json!({"name": "older"})).await);
    let (status, body) = h.call(Method::GET, &format!("gadgets/{older}/_history"), None).await;
    assert_eq!((status, versions(&body).len()), (StatusCode::OK, 0), "{body}");

    h.system_update(COLLECTIONS, collection, json!({"trackHistory": true}), true)
        .await;
    h.call(
        Method::PATCH,
        &format!("gadgets/{older}"),
        Some(document(json!({"name": "o2"}))),
    )
    .await;
    let (_, body) = h.call(Method::GET, &format!("gadgets/{older}/_history"), None).await;
    assert_eq!(versions(&body), [1]);
    assert_eq!(body["data"][0]["attributes"]["changeType"], "UPDATED");

    h.system_update(COLLECTIONS, collection, json!({"trackHistory": false}), true)
        .await;
    h.call(
        Method::PATCH,
        &format!("gadgets/{older}"),
        Some(document(json!({"name": "o3"}))),
    )
    .await;
    let (_, body) = h.call(Method::GET, &format!("gadgets/{older}/_history"), None).await;
    assert_eq!(versions(&body), [1]);
    h.stop().await;
}

/// C2, R11: no read is the `403` of a list, on every route.
#[sqlx::test(migrations = false)]
async fn no_read_is_403_on_every_route(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    tracked(&h, fields()).await;
    let record = id(&h.create("gadgets", json!({"name": "one"})).await);
    h.deny("gadgets");
    for route in [
        format!("gadgets/{record}/_history"),
        format!("gadgets/{record}/_history/1"),
        format!("gadgets/{record}/_diff?fromVersion=1&toVersion=1"),
        "gadgets/_history".to_owned(),
    ] {
        let (status, body) = h.call(Method::GET, &route, None).await;
        assert_eq!((status, code(&body)), (StatusCode::FORBIDDEN, "FORBIDDEN"), "{route}");
    }
    h.stop().await;
}

/// R11, C9: outside a narrowed scope a foreign, a deleted and a missing record answer alike on
/// every route; a version is named only on a record the caller may read.
#[sqlx::test(migrations = false)]
async fn a_foreign_and_a_missing_record_answer_alike(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    tracked(&h, fields()).await;
    let foreign = id(&h.create("gadgets", json!({"name": "small", "size": 1})).await);
    let deleted = id(&h.create("gadgets", json!({"name": "gone", "size": 9})).await);
    let mine = id(&h.create("gadgets", json!({"name": "big", "size": 9})).await);
    h.call(Method::DELETE, &format!("gadgets/{deleted}"), None).await;
    h.narrow("gadgets", 5);
    let absent = Uuid::now_v7().to_string();
    let stripped = |body: &Value, id: &str| {
        let mut errors = body["errors"].clone();
        errors[0].as_object_mut().unwrap().remove("id");
        let meta = errors[0]["meta"].as_object_mut();
        if let Some(meta) = meta {
            meta.remove("requestId");
            meta.remove("path");
        }
        errors.to_string().replace(id, "ID")
    };
    for route in [
        "_history",
        "_history/1",
        "_history/abc",
        "_diff?fromVersion=1&toVersion=1",
    ] {
        let (status, missing) = h.call(Method::GET, &format!("gadgets/{absent}/{route}"), None).await;
        assert_eq!(
            (status, code(&missing)),
            (StatusCode::NOT_FOUND, "NOT_FOUND"),
            "{route}"
        );
        for other in [&foreign, &deleted] {
            let (status, body) = h.call(Method::GET, &format!("gadgets/{other}/{route}"), None).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{route}");
            assert_eq!(stripped(&body, other), stripped(&missing, &absent), "{route}");
        }
    }
    let (status, body) = h.call(Method::GET, &format!("gadgets/{mine}/_history"), None).await;
    assert_eq!((status, versions(&body).len()), (StatusCode::OK, 1), "{body}");
    let (status, body) = h.call(Method::GET, &format!("gadgets/{mine}/_history/abc"), None).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert!(detail(&body).contains("abc"), "{body}");
    let (status, body) = h.call(Method::GET, "gadgets/_history", None).await;
    assert_eq!((status, code(&body)), (StatusCode::FORBIDDEN, "FORBIDDEN"));
    h.stop().await;
}

/// Read step 2: a narrowed miss never reaches the versions, so it costs what a missing id costs.
/// With the table renamed away a query of versions would be a `500`.
#[sqlx::test(migrations = false)]
async fn narrowed_miss_queries_no_versions(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    tracked(&h, fields()).await;
    let foreign = id(&h.create("gadgets", json!({"name": "small", "size": 1})).await);
    h.narrow("gadgets", 5);
    let mut admin = h.tdb.admin().await;
    sqlx::raw_sql("ALTER TABLE data_record_version RENAME TO data_record_version_away")
        .execute(&mut admin)
        .await
        .unwrap();
    for route in ["_history", "_history/1", "_diff?fromVersion=1&toVersion=1"] {
        let (status, body) = h.call(Method::GET, &format!("gadgets/{foreign}/{route}"), None).await;
        assert_eq!(
            (status, code(&body)),
            (StatusCode::NOT_FOUND, "NOT_FOUND"),
            "{route}: {body}"
        );
    }
    h.stop().await;
}

/// C9, C15, read 5: an all-row reader reads and finds a deleted record's versions; a diff to
/// `current` of it is `404`; the collection history takes only its two filters.
#[sqlx::test(migrations = false)]
async fn a_deleted_record_is_found_through_the_collection_history(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    tracked(&h, fields()).await;
    let gone = id(&h.create("gadgets", json!({"name": "gone"})).await);
    let kept = id(&h.create("gadgets", json!({"name": "kept"})).await);
    h.call(Method::DELETE, &format!("gadgets/{gone}"), None).await;

    let (status, body) = h.call(Method::GET, &format!("gadgets/{gone}/_history"), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(versions(&body), [2, 1]);
    let (status, body) = h
        .call(
            Method::GET,
            &format!("gadgets/{gone}/_diff?fromVersion=1&toVersion=current"),
            None,
        )
        .await;
    assert_eq!((status, code(&body)), (StatusCode::NOT_FOUND, "NOT_FOUND"), "{body}");

    let (status, body) = h
        .call(Method::GET, "gadgets/_history?filter[changeType][eq]=DELETED", None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"].as_array().unwrap().len(), 1);
    assert_eq!(*related(&body["data"][0], "record"), json!(gone));
    assert!(
        body["data"][0]["links"]["self"]
            .as_str()
            .unwrap()
            .ends_with(&format!("{gone}/_history/2")),
        "{body}"
    );
    let (_, body) = h
        .call(
            Method::GET,
            &format!("gadgets/_history?filter[recordId][eq]={kept}"),
            None,
        )
        .await;
    assert_eq!(versions(&body), [1]);
    let (_, body) = h.call(Method::GET, "gadgets/_history", None).await;
    assert_eq!(body["meta"]["page"]["total"], 3);

    for refused in [
        "gadgets/_history?filter[changedBy][eq]=x",
        "gadgets/_history?filter[recordId][eq]=nope",
        "gadgets/_history?filter[changeType][eq]=RENAMED",
        "gadgets/_history?filter[changeType][in]=DELETED",
        "gadgets/_history?sort=createdAt",
    ] {
        let (status, body) = h.call(Method::GET, refused, None).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}: {body}");
    }
    for other in ["collections/_history", "users/_history"] {
        let (status, _) = h.call(Method::GET, other, None).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{other}");
    }
    h.stop().await;
}

/// § 4: a revert of a data record is `404` before anything reads a version.
#[sqlx::test(migrations = false)]
async fn revert_on_a_data_record_is_404(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    tracked(&h, fields()).await;
    let record = id(&h.create("gadgets", json!({"name": "one"})).await);
    let mut answers = BTreeSet::new();
    for version in [1, 99] {
        let (status, body) = h
            .call(
                Method::POST,
                &format!("gadgets/{record}/_revert"),
                Some(revert_to(version)),
            )
            .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
        answers.insert(detail(&body).to_owned());
    }
    assert_eq!(answers.len(), 1);
    h.stop().await;
}

/// R12, C10 through the routes: what a field set removes is gone from every output, and a diff
/// works on what stays.
#[sqlx::test(migrations = false)]
async fn a_field_set_binds_every_route(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    tracked(&h, fields()).await;
    let record = id(&h
        .create("gadgets", json!({"name": "one", "note": "sentinel-old"}))
        .await);
    let path = format!("gadgets/{record}");
    h.call(
        Method::PATCH,
        &path,
        Some(document(json!({"note": "sentinel-new", "name": "two"}))),
    )
    .await;
    h.call(Method::PATCH, &path, Some(document(json!({"note": "sentinel-last"}))))
        .await;
    h.rules.lock().unwrap().fields.insert(
        "gadgets".to_owned(),
        ["name", "size", "createdAt", "createdBy", "updatedAt", "updatedBy"]
            .map(str::to_owned)
            .into(),
    );
    for route in [
        format!("{path}/_history"),
        format!("{path}/_history/2"),
        format!("{path}/_diff?fromVersion=1&toVersion=2"),
        format!("{path}/_diff?fromVersion=1&toVersion=current"),
        "gadgets/_history".to_owned(),
    ] {
        let (status, body) = h.call(Method::GET, &route, None).await;
        assert_eq!(status, StatusCode::OK, "{route}: {body}");
        let text = body.to_string();
        assert!(!text.contains("sentinel") && !text.contains("note"), "{route}: {text}");
    }
    let (_, body) = h.call(Method::GET, &format!("{path}/_history"), None).await;
    assert_eq!(body["data"][0]["attributes"]["versionNumber"], 3);
    assert_eq!(body["data"][0]["attributes"]["changedFields"], json!([]));
    let (_, body) = h
        .call(Method::GET, &format!("{path}/_diff?fromVersion=1&toVersion=2"), None)
        .await;
    let changes = body["data"]["attributes"]["changes"].as_array().unwrap();
    assert_eq!(changes.len(), 1, "{body}");
    assert_eq!(changes[0]["field"], "name");
    h.stop().await;
}

/// C10: with `updatedAt` hidden the collection history orders by record and version, and shows no
/// time.
#[sqlx::test(migrations = false)]
async fn hidden_time_orders_by_record(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    tracked(&h, fields()).await;
    let first = id(&h.create("gadgets", json!({"name": "a"})).await);
    let second = id(&h.create("gadgets", json!({"name": "b"})).await);
    h.call(
        Method::PATCH,
        &format!("gadgets/{first}"),
        Some(document(json!({"name": "a2"}))),
    )
    .await;
    let (_, body) = h.call(Method::GET, "gadgets/_history", None).await;
    let order = |body: &Value| -> Vec<(String, i64)> {
        body["data"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| {
                (
                    related(v, "record").as_str().unwrap().to_owned(),
                    v["attributes"]["versionNumber"].as_i64().unwrap(),
                )
            })
            .collect()
    };
    assert_eq!(
        order(&body),
        [(first.clone(), 2), (second.clone(), 1), (first.clone(), 1)]
    );
    h.rules.lock().unwrap().fields.insert(
        "gadgets".to_owned(),
        ["name", "createdAt", "createdBy", "updatedBy"]
            .map(str::to_owned)
            .into(),
    );
    let (_, body) = h.call(Method::GET, "gadgets/_history", None).await;
    assert_eq!(order(&body), [(first.clone(), 2), (first, 1), (second, 1)]);
    let later = &body["data"][0]["attributes"];
    assert!(later.get("createdAt").is_none(), "{body}");
    h.stop().await;
}

/// C10: version 1's own members follow `createdAt` and `createdBy`, and its snapshot's copies of
/// them go with them.
#[sqlx::test(migrations = false)]
async fn hidden_created_at_drops_updated_at_from_version_1(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    tracked(&h, fields()).await;
    let record = id(&h.create("gadgets", json!({"name": "a"})).await);
    h.rules.lock().unwrap().fields.insert(
        "gadgets".to_owned(),
        ["name", "updatedAt", "updatedBy"].map(str::to_owned).into(),
    );
    let (_, body) = h.call(Method::GET, &format!("gadgets/{record}/_history/1"), None).await;
    let attributes = &body["data"]["attributes"];
    assert!(attributes.get("createdAt").is_none(), "{body}");
    assert!(attributes["snapshot"].get("updatedAt").is_none(), "{body}");
    assert!(attributes["snapshot"].get("updatedBy").is_none(), "{body}");
    assert!(body["data"]["relationships"].get("changedBy").is_none(), "{body}");
    h.stop().await;
}

/// R15: another tenant's record id answers as missing, and its rows are not visible by RLS.
#[sqlx::test(migrations = false)]
async fn tenant_isolation(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    tracked(&h, fields()).await;
    let record = id(&h.create("gadgets", json!({"name": "a"})).await);
    let (other, _) = h.other_tenant("tenant-b").await;
    let mut tx =
        h.db.begin_tenant(&other, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let visible: i64 = sqlx::query_scalar("SELECT count(*) FROM data_record_version")
        .fetch_one(tx.conn())
        .await
        .unwrap();
    assert_eq!(visible, 0);
    tx.commit().await.unwrap();
    let (_, body) = h.call(Method::GET, &format!("gadgets/{record}/_history"), None).await;
    assert_eq!(versions(&body), [1]);
    h.stop().await;
}

/// C6: a platform writer's version is `SYSTEM`, with no author.
#[sqlx::test(migrations = false)]
async fn platform_write_is_system(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    tracked(&h, fields()).await;
    let written = write_as(
        &h,
        &Actor::Platform(PlatformWriter::TESTING),
        "gadgets",
        json!({"name": "a"}),
    )
    .await;
    let record = written.record["id"].as_str().unwrap().to_owned();
    let (_, body) = h.call(Method::GET, &format!("gadgets/{record}/_history"), None).await;
    assert_eq!(body["data"][0]["attributes"]["changeSource"], "SYSTEM");
    assert_eq!(body["data"][0]["relationships"]["changedBy"]["data"], Value::Null);
    h.stop().await;
}

/// C5, C6: a platform admin over HTTP is `API`, and a foreign id is stamped into no tenant's row.
#[sqlx::test(migrations = false)]
async fn platform_admin_and_guest_are_api(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    tracked(&h, fields()).await;
    let actor = Actor::PlatformAdmin {
        user_id: Uuid::now_v7(),
        home_tenant_id: TenantId::generate(),
    };
    let written = write_as(&h, &actor, "gadgets", json!({"name": "a"})).await;
    let record = written.record["id"].as_str().unwrap().to_owned();
    let (_, body) = h.call(Method::GET, &format!("gadgets/{record}/_history"), None).await;
    assert_eq!(body["data"][0]["attributes"]["changeSource"], "API");
    assert_eq!(body["data"][0]["relationships"]["changedBy"]["data"], Value::Null);
    h.stop().await;
}

/// C10: a version's id is random, so it does not date the version.
#[sqlx::test(migrations = false)]
async fn version_id_is_not_time_ordered(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    tracked(&h, fields()).await;
    let record = id(&h.create("gadgets", json!({"name": "a"})).await);
    let (_, body) = h.call(Method::GET, &format!("gadgets/{record}/_history"), None).await;
    let version = crate::testing::parse_any(body["data"][0]["id"].as_str().unwrap()).unwrap();
    assert_eq!(version.get_version_num(), 4);
    h.stop().await;
}

/// C4: a version that cannot be written fails the write, with no record and no event left.
#[sqlx::test(migrations = false)]
async fn failed_version_rolls_back_the_record(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let collection = tracked(&h, fields()).await;
    let mut admin = h.tdb.admin().await;
    sqlx::raw_sql("ALTER TABLE data_record_version ADD CONSTRAINT refused CHECK (false) NOT VALID")
        .execute(&mut admin)
        .await
        .unwrap();
    let before: i64 = sqlx::query_scalar("SELECT count(*) FROM outbox")
        .fetch_one(&mut admin)
        .await
        .unwrap();
    let (status, body) = h
        .call(Method::POST, "gadgets", Some(document(json!({"name": "a"}))))
        .await;
    assert!(status.is_server_error(), "{status}: {body}");
    assert_eq!(h.count("gadgets").await, 0);
    assert_eq!(version_count(&h, collection).await, 0);
    let after: i64 = sqlx::query_scalar("SELECT count(*) FROM outbox")
        .fetch_one(&mut admin)
        .await
        .unwrap();
    assert_eq!(after, before);
    h.stop().await;
}

/// C4: a write that rolls back after its version leaves neither behind.
#[sqlx::test(migrations = false)]
async fn rollback_leaves_no_version_and_no_event(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let collection = tracked(&h, fields()).await;
    let actor = h.actor();
    let mut tx =
        h.db.begin_tenant(&h.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let gadgets = resolved(&h, &mut tx, "gadgets").await.collection;
    let request = Request::testing(&actor, None, None);
    h.pipeline
        .create(
            &mut Tx::Tenant(&mut tx),
            &request,
            &gadgets,
            record(json!({"name": "a"})),
        )
        .await
        .unwrap();
    drop(tx);
    assert_eq!(version_count(&h, collection).await, 0);
    assert_eq!(h.count("gadgets").await, 0);
    h.stop().await;
}

/// C14, S4: a record write changes no control row.
#[sqlx::test(migrations = false)]
async fn record_write_touches_no_control_table(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    tracked(&h, fields()).await;
    let digest = "SELECT md5(string_agg(t::text, '|' ORDER BY t::text)) FROM ( \
                  SELECT c::text AS t FROM collection c UNION ALL SELECT f::text FROM field f \
                  UNION ALL SELECT v::text FROM record_version v) rows";
    let mut admin = h.tdb.admin().await;
    let before: String = sqlx::query_scalar(digest).fetch_one(&mut admin).await.unwrap();
    let record = id(&h.create("gadgets", json!({"name": "a"})).await);
    h.call(
        Method::PATCH,
        &format!("gadgets/{record}"),
        Some(document(json!({"name": "b"}))),
    )
    .await;
    h.call(Method::DELETE, &format!("gadgets/{record}"), None).await;
    let after: String = sqlx::query_scalar(digest).fetch_one(&mut admin).await.unwrap();
    assert_eq!(before, after);
    h.stop().await;
}

/// R9: a cascade versions each record it touches, each with its own time.
#[sqlx::test(migrations = false)]
async fn cascade_versions_each_record(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    cascade_collections(&h).await;
    let mut admin = h.tdb.admin().await;
    let ids: Vec<Uuid> =
        sqlx::query_scalar("SELECT id FROM collection WHERE name IN ('projects', 'tasks', 'linkrefs')")
            .fetch_all(&mut admin)
            .await
            .unwrap();
    for collection in ids {
        h.system_update(COLLECTIONS, collection, json!({"trackHistory": true}), true)
            .await;
    }
    let project = id(&h.create("projects", json!({"title": "p"})).await);
    let task = id(&h
        .create_document(
            "tasks",
            linked(
                json!({"title": "t"}),
                &[("project", "projects", Some(project.as_str()))],
            ),
        )
        .await);
    let link = id(&h
        .create_document(
            "linkrefs",
            linked(json!({"label": "l"}), &[("task", "tasks", Some(task.as_str()))]),
        )
        .await);
    let (status, body) = h.call(Method::DELETE, &format!("projects/{project}"), None).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");

    let newest = |rest: String| {
        let h = &h;
        async move {
            let (_, body) = h.call(Method::GET, &rest, None).await;
            body["data"][0]["attributes"].clone()
        }
    };
    assert_eq!(newest(format!("tasks/{task}/_history")).await["changeType"], "DELETED");
    let cleared = newest(format!("linkrefs/{link}/_history")).await;
    assert_eq!(cleared["changeType"], "UPDATED");
    assert_eq!(cleared["changedFields"], json!(["task"]));

    let times: Vec<String> = sqlx::query_scalar(
        "SELECT created_at::text FROM data_record_version WHERE change_type <> 'CREATED' ORDER BY created_at",
    )
    .fetch_all(&mut admin)
    .await
    .unwrap();
    assert_eq!(times.len(), 3, "{times:?}");
    assert_eq!(times.iter().collect::<BTreeSet<_>>().len(), 3, "{times:?}");
    h.stop().await;
}

/// R8: a collection's versions go when it is deleted.
#[sqlx::test(migrations = false)]
async fn collection_delete_removes_its_versions(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let collection = tracked(&h, fields()).await;
    h.create("gadgets", json!({"name": "a"})).await;
    assert_eq!(version_count(&h, collection).await, 1);
    h.system_write(COLLECTIONS, Some(collection), Value::Null).await;
    assert_eq!(version_count(&h, collection).await, 0);
    h.stop().await;
}

/// R8: the drop's lock waits for a writer in flight, and the removal runs after it.
#[sqlx::test(migrations = false)]
async fn a_write_racing_a_collection_delete_leaves_no_version(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let collection = tracked(&h, fields()).await;
    let actor = h.actor();
    let request = Request::testing(&actor, None, None);
    let mut writer =
        h.db.begin_tenant(&h.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let gadgets = resolved(&h, &mut writer, "gadgets").await.collection;
    let mut written = h
        .pipeline
        .create(
            &mut Tx::Tenant(&mut writer),
            &request,
            &gadgets,
            record(json!({"name": "a"})),
        )
        .await
        .unwrap();
    let pending = std::mem::take(&mut written.pending);
    let remove = h.system_write(COLLECTIONS, Some(collection), Value::Null);
    let commit = async {
        tokio::time::sleep(Duration::from_millis(300)).await;
        h.commit(writer, pending, false).await;
    };
    tokio::join!(remove, commit);
    assert_eq!(version_count(&h, collection).await, 0);
    h.stop().await;
}

/// Design → Protected fields: a field delete takes its key from every version, tracked or not, and
/// a new field reusing the name matches nothing. A money field is one key: its currency is a member
/// of the value (kn-dev spec p10/03 R31).
#[sqlx::test(migrations = false)]
async fn a_field_delete_removes_its_keys_and_companions(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let collection = tracked(
        &h,
        json!([
            {"name": "name", "type": "STRING", "required": true},
            {"name": "price", "type": "MONEY"},
            {"name": "note", "type": "STRING"},
        ]),
    )
    .await;
    let record = id(&h
        .create(
            "gadgets",
            json!({"name": "a", "price": {"amount": "5.00", "currency": "USD"}, "note": "keep"}),
        )
        .await);
    h.call(
        Method::PATCH,
        &format!("gadgets/{record}"),
        Some(document(json!({"price": {"amount": "5.00", "currency": "EUR"}}))),
    )
    .await;
    let (_, body) = h.call(Method::GET, &format!("gadgets/{record}/_history"), None).await;
    // A change of currency alone is a change of the value (R31): one key, one object.
    assert_eq!(body["data"][0]["attributes"]["changedFields"], json!(["price"]));
    assert_eq!(
        body["data"][0]["attributes"]["snapshot"]["price"],
        json!({"amount": "5.00", "currency": "EUR"})
    );

    let price = field_id(&h, collection, "price").await;
    h.system_update(COLLECTIONS, collection, json!({"trackHistory": false}), true)
        .await;
    h.system_write(FIELDS, Some(price), Value::Null).await;
    let key = price.to_string();
    for (_, _, changed, snapshot) in stored_rows(&h, &record).await {
        let text = format!("{changed}{snapshot}");
        assert!(!text.contains(&key), "{text}");
        assert!(text.contains("keep"), "{text}");
    }
    h.stop().await;
}

/// Design → Protected fields: a writer in flight commits before the `DROP COLUMN` gets its lock,
/// and the removal after it takes that writer's key too.
#[sqlx::test(migrations = false)]
async fn a_write_racing_a_field_delete_leaves_no_key(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let collection = tracked(&h, fields()).await;
    let note = field_id(&h, collection, "note").await;
    let actor = h.actor();
    let request = Request::testing(&actor, None, None);
    let mut writer =
        h.db.begin_tenant(&h.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let gadgets = resolved(&h, &mut writer, "gadgets").await.collection;
    let mut written = h
        .pipeline
        .create(
            &mut Tx::Tenant(&mut writer),
            &request,
            &gadgets,
            record(json!({"name": "a", "note": "racing"})),
        )
        .await
        .unwrap();
    let pending = std::mem::take(&mut written.pending);
    let remove = h.system_write(FIELDS, Some(note), Value::Null);
    let commit = async {
        tokio::time::sleep(Duration::from_millis(300)).await;
        h.commit(writer, pending, false).await;
    };
    tokio::join!(remove, commit);
    let rows = stored_rows(&h, written.record["id"].as_str().unwrap()).await;
    assert_eq!(rows.len(), 1);
    let text = format!("{}{}", rows[0].2, rows[0].3);
    assert!(!text.contains(&note.to_string()) && !text.contains("racing"), "{text}");
    h.stop().await;
}

/// Write: `trackHistory` comes from the served definition, and a request on an older one retries
/// from the database, so a write right after the flag writes a version.
#[sqlx::test(migrations = false)]
async fn a_stale_definition_writes_after_retry(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let collection = h.define("gadgets", Some("name"), fields(), true).await;
    h.system_update(COLLECTIONS, collection, json!({"trackHistory": true}), false)
        .await;
    let record = id(&h.create("gadgets", json!({"name": "a"})).await);
    assert_eq!(stored_rows(&h, &record).await.len(), 1);
    h.stop().await;
}

/// Write: a stored platform-derived value stays out of snapshots, `changedFields` and `_diff`, and
/// a change to it alone writes no version.
#[sqlx::test(migrations = false)]
async fn a_rollup_stays_out_of_snapshots_and_diff(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    h.system_write(
        core_model::kernel::FIELD_TYPES,
        None,
        json!({"key": "CUSTOM_ROLL", "displayName": "Roll", "storageType": "integer", "active": true}),
    )
    .await;
    let mut admin = h.tdb.admin().await;
    sqlx::query("UPDATE field_type SET platform_derived = true WHERE key = 'CUSTOM_ROLL'")
        .execute(&mut admin)
        .await
        .unwrap();
    let collection = h
        .define(
            "gadgets",
            Some("name"),
            json!([{"name": "name", "type": "STRING", "required": true}]),
            true,
        )
        .await;
    h.system_write(
        FIELDS,
        None,
        json!({"collectionId": collection.to_string(), "name": "total", "fieldType": "CUSTOM_ROLL"}),
    )
    .await;
    h.system_update(COLLECTIONS, collection, json!({"trackHistory": true}), true)
        .await;
    let record = id(&h.create("gadgets", json!({"name": "a", "total": 1})).await);
    let path = format!("gadgets/{record}");
    h.call(Method::PATCH, &path, Some(document(json!({"total": 2})))).await;
    let total = field_id(&h, collection, "total").await.to_string();
    let rows = stored_rows(&h, &record).await;
    assert_eq!(rows.len(), 1);
    assert!(!format!("{}{}", rows[0].2, rows[0].3).contains(&total));
    let (_, body) = h
        .call(
            Method::GET,
            &format!("{path}/_diff?fromVersion=1&toVersion=current"),
            None,
        )
        .await;
    assert_eq!(body["data"]["attributes"]["changes"], json!([]), "{body}");
    h.stop().await;
}

/// C14, S4: the data side's statements name only its own table and the tenant's rows, so a data
/// database can leave `public` without them changing.
#[test]
fn no_statement_joins_public() {
    let source = include_str!("../../../core-metadata/src/history/data.rs");
    for needle in [
        "public.",
        " JOIN ",
        " join ",
        "FROM record_version",
        "FROM collection",
        "FROM field",
    ] {
        assert!(!source.contains(needle), "{needle}");
    }
}

/// Kn-dev spec p9/05 R15: at a node, the readable check and the version read run in one
/// transaction, so they read one snapshot: a move committed between them is not seen, and the
/// next transaction at the node no longer finds the record.
#[sqlx::test(migrations = false)]
async fn versions_read_in_the_checks_transaction(pool: PgPoolOptions, connect: PgConnectOptions) {
    use core_query::grammar::Reach;
    use core_query::pagination::Page;
    let h = Harness::new(pool, connect).await;
    let collection = h.define("gadgets", Some("name"), gadget_fields(), true).await;
    h.system_update(COLLECTIONS, collection, json!({"trackHistory": true}), true)
        .await;
    let t = h.tree().await;
    let g = h.at("gadgets", t.a1, json!({"name": "g"})).await;
    let (status, body) = h
        .call(
            Method::PATCH,
            &format!("gadgets/{g}"),
            Some(document(json!({"size": 3}))),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let id = crate::testing::parse_any(&g).unwrap();
    let scope = ReadScope::testing_all().with_reach(Reach::Nodes(vec![t.a, t.a1].into()));
    let page = Page {
        number: 1,
        size: 10,
        requested: None,
    };
    let mut tx =
        h.db.begin_tenant_read(&h.scope, kn_db::NodeBinding::node(t.a))
            .await
            .unwrap();
    let gadgets = h
        .engine
        .resolve(&mut tx, "gadgets", Fresh::Registry)
        .await
        .unwrap()
        .collection;
    assert!(h.engine.readable(&mut tx, &gadgets, &scope, id).await.unwrap());
    // Between the check and the read, a root request moves the record to B and commits.
    let b = t.b.to_string();
    let doc = linked(json!({}), &[("orgNode", "org-nodes", Some(b.as_str()))]);
    let (status, body) = h.call(Method::PATCH, &format!("gadgets/{g}"), Some(doc)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let versions = h
        .engine
        .history(
            &mut tx,
            &gadgets,
            &gadgets.prefixes.wire(gadgets.name(), &g),
            &page,
            &scope,
        )
        .await
        .unwrap();
    assert_eq!(versions.versions.len(), 2, "the move's version is not in the snapshot");
    assert!(
        h.engine
            .version(&mut tx, &gadgets, &gadgets.prefixes.wire(gadgets.name(), &g), 2, &scope)
            .await
            .is_ok()
    );
    tx.rollback().await.unwrap();
    let mut tx =
        h.db.begin_tenant_read(&h.scope, kn_db::NodeBinding::node(t.a))
            .await
            .unwrap();
    assert!(
        h.engine
            .history(
                &mut tx,
                &gadgets,
                &gadgets.prefixes.wire(gadgets.name(), &g),
                &page,
                &scope
            )
            .await
            .is_err(),
        "the next transaction sees the move"
    );
    tx.rollback().await.unwrap();
    h.stop().await;
}
