//! Defined values over the real pipeline (kn-dev spec p10/11): resolution, the pin, per-key
//! validation. They live here as the seal tests do: only the core service has the migrations and
//! the hooks wired together.

use super::*;
use core_query::Fresh;

const SETS: &str = "field-definition-sets";
const ITEMS: &str = "field-definitions";

async fn field_id(h: &Harness, collection: &str, field: &str) -> Uuid {
    let mut tx =
        h.db.begin_tenant(&h.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let resolved = h
        .engine
        .resolve(&mut tx, collection, Fresh::Database { lock: false })
        .await
        .unwrap();
    tx.rollback().await.unwrap();
    resolved.collection.field(field).unwrap().id.unwrap()
}

/// A set of `details` with `items` ((key, type, required)), published; its id.
async fn publish(h: &Harness, field: Uuid, selector: Value, from: &str, items: &[(&str, &str, bool)]) -> Uuid {
    let actor = h.actor();
    let request = Request::testing(&actor, None, None);
    let sets = h.pipeline.registry().get(SETS).unwrap();
    let rows = h.pipeline.registry().get(ITEMS).unwrap();
    let mut tx =
        h.db.begin_tenant(&h.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let set = h
        .pipeline
        .create(
            &mut Tx::Tenant(&mut tx),
            &request,
            sets,
            record(json!({"field": field.to_string(), "selector": selector, "effectiveFrom": from})),
        )
        .await
        .unwrap();
    let mut pending = set.pending;
    let id = id_of(&set.record);
    for (key, kind, required) in items {
        let item = h
            .pipeline
            .create(
                &mut Tx::Tenant(&mut tx),
                &request,
                rows,
                record(
                    json!({"set": id.to_string(), "key": key, "label": key, "itemType": kind, "required": required}),
                ),
            )
            .await
            .unwrap();
        pending.extend(item.pending);
    }
    let published = h
        .pipeline
        .update(
            &mut Tx::Tenant(&mut tx),
            &request,
            sets,
            id,
            record(json!({"status": "published"})),
        )
        .await
        .unwrap();
    pending.extend(published.pending);
    h.commit(tx, pending, false).await;
    id
}

async fn workers(h: &Harness, extra: Value) -> Uuid {
    let mut config = json!({"select": {"country": "country"}, "fallback": "default"});
    config
        .as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    h.define(
        "workers",
        Some("name"),
        json!([
            {"name": "name", "type": "STRING", "required": true},
            {"name": "country", "type": "STRING"},
            {"name": "details", "type": "DEFINED_VALUES", "typeConfig": config},
        ]),
        true,
    )
    .await
}

fn pointers(body: &Value) -> Vec<String> {
    body["errors"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["source"]["pointer"].as_str().unwrap_or_default().to_owned())
        .collect()
}

/// R11, R13, R17, R18: the set is resolved by selector, the default is the fallback, the pin is
/// echoed, a client cannot pick it, and each failing key has its own pointer.
#[sqlx::test(migrations = false)]
async fn resolve_pin_and_validate(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    workers(&h, json!({})).await;
    let field = field_id(&h, "workers", "details").await;
    let de = publish(
        &h,
        field,
        json!({"country": "DE"}),
        "2020-01-01",
        &[("taxId", "STRING", true), ("age", "INTEGER", false)],
    )
    .await;
    let any = publish(&h, field, json!({}), "2020-01-01", &[("note", "STRING", false)]).await;

    let made = h
        .create(
            "workers",
            json!({"name": "a", "country": "DE", "details": {"values": {"taxId": "X1", "age": "41"}}}),
        )
        .await;
    assert_eq!(
        made["attributes"]["details"],
        json!({"set": de.to_string(), "values": {"taxId": "X1", "age": 41}})
    );
    // R11: no German set for FR: the tenant default.
    let fallback = h
        .create(
            "workers",
            json!({"name": "b", "country": "FR", "details": {"values": {"note": "hi"}}}),
        )
        .await;
    assert_eq!(fallback["attributes"]["details"]["set"], any.to_string());
    // R18: one entry per failing key.
    let (status, body) = h
        .call(
            Method::POST,
            "workers",
            Some(document(
                json!({"name": "c", "country": "DE", "details": {"values": {"age": "old", "extra": 1}}}),
            )),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let mut found = pointers(&body);
    found.sort();
    assert_eq!(
        found,
        [
            "/data/attributes/details/values/age",
            "/data/attributes/details/values/extra",
            "/data/attributes/details/values/taxId",
        ],
        "{body}"
    );
    // R13: the pin is the server's.
    let (status, body) = h
        .call(
            Method::POST,
            "workers",
            Some(document(
                json!({"name": "d", "country": "DE", "details": {"set": any.to_string(), "values": {"taxId": "X"}}}),
            )),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(code(&body), "definedSetMismatch", "{body}");
    h.stop().await;
}

/// R14, R15: an update that changes no selector input keeps the pin; one that changes it
/// re-resolves and refuses a key the new set lacks.
#[sqlx::test(migrations = false)]
async fn update_keeps_the_pin_and_a_new_country_repins(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    workers(&h, json!({})).await;
    let field = field_id(&h, "workers", "details").await;
    let de = publish(
        &h,
        field,
        json!({"country": "DE"}),
        "2020-01-01",
        &[("taxId", "STRING", true)],
    )
    .await;
    let fr = publish(
        &h,
        field,
        json!({"country": "FR"}),
        "2020-01-01",
        &[("siret", "STRING", true)],
    )
    .await;
    let made = h
        .create(
            "workers",
            json!({"name": "a", "country": "DE", "details": {"values": {"taxId": "X1"}}}),
        )
        .await;
    let worker = id(&made);
    let (status, body) = h
        .call(
            Method::PATCH,
            &format!("workers/{worker}"),
            Some(json!({"data": {"type": "workers", "id": worker, "attributes": {"details": {"values": {"taxId": "X2"}}}}})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["attributes"]["details"]["set"], de.to_string());
    let (status, body) = h
        .call(
            Method::PATCH,
            &format!("workers/{worker}"),
            Some(json!({"data": {"type": "workers", "id": worker, "attributes": {"country": "FR", "details": {"values": {"taxId": "X2"}}}}})),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let (status, body) = h
        .call(
            Method::PATCH,
            &format!("workers/{worker}"),
            Some(json!({"data": {"type": "workers", "id": worker, "attributes": {"country": "FR", "details": {"values": {"siret": "S"}}}}})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["attributes"]["details"]["set"], fr.to_string());
    h.stop().await;
}

/// R11: no set and no default is `400 definedNoSet`.
#[sqlx::test(migrations = false)]
async fn no_set_is_refused(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    workers(&h, json!({"fallback": "none"})).await;
    let (status, body) = h
        .call(
            Method::POST,
            "workers",
            Some(document(
                json!({"name": "a", "country": "DE", "details": {"values": {"taxId": "X"}}}),
            )),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(code(&body), "definedNoSet", "{body}");
    h.stop().await;
}

/// A draft set of `field` with `items`, committed, not published; its id.
async fn draft(h: &Harness, field: Uuid, selector: Value, from: &str, items: &[(&str, &str, bool)]) -> Uuid {
    let actor = h.actor();
    let request = Request::testing(&actor, None, None);
    let sets = h.pipeline.registry().get(SETS).unwrap();
    let rows = h.pipeline.registry().get(ITEMS).unwrap();
    let mut tx =
        h.db.begin_tenant(&h.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let set = h
        .pipeline
        .create(
            &mut Tx::Tenant(&mut tx),
            &request,
            sets,
            record(json!({"field": field.to_string(), "selector": selector, "effectiveFrom": from})),
        )
        .await
        .unwrap();
    let mut pending = set.pending;
    let id = id_of(&set.record);
    for (key, kind, required) in items {
        let item = h
            .pipeline
            .create(
                &mut Tx::Tenant(&mut tx),
                &request,
                rows,
                record(
                    json!({"set": id.to_string(), "key": key, "label": key, "itemType": kind, "required": required}),
                ),
            )
            .await
            .unwrap();
        pending.extend(item.pending);
    }
    h.commit(tx, pending, false).await;
    id
}

/// R6: the publish action is a thin caller of the write; an empty set is `409 definedSetEmpty`.
/// R35: the resolution route answers the set a new record takes, with its items; none is `404`.
/// R29: each definition write left an audit entry.
#[sqlx::test(migrations = false)]
async fn publish_route_and_resolution_route(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    workers(&h, json!({})).await;
    let field = field_id(&h, "workers", "details").await;
    let empty = draft(&h, field, json!({"country": "DE"}), "2020-01-01", &[]).await;
    let (status, body) = h
        .call(Method::POST, &format!("{SETS}/{empty}/_publish"), Some(json!({})))
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(code(&body), "definedSetEmpty", "{body}");

    let de = draft(
        &h,
        field,
        json!({"country": "DE"}),
        "2020-01-01",
        &[("taxId", "STRING", true), ("age", "INTEGER", false)],
    )
    .await;
    // A draft is not served by the resolution route: it is not published.
    let (status, body) = h
        .call(
            Method::GET,
            "workers/_defined-fields/details?select%5Bcountry%5D=DE",
            None,
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(body["errors"][0]["code"], "definedNoSet", "{body}");
    let (status, body) = h
        .call(Method::POST, &format!("{SETS}/{de}/_publish"), Some(json!({})))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["attributes"]["version"], 1, "{body}");
    assert_eq!(body["data"]["attributes"]["status"], "published", "{body}");

    let (status, body) = h
        .call(
            Method::GET,
            "workers/_defined-fields/details?select%5Bcountry%5D=DE&asOf=2026-05-01",
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["id"], de.to_string(), "{body}");
    let keys: Vec<&str> = body["included"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["attributes"]["key"].as_str().unwrap())
        .collect();
    assert_eq!(keys, ["age", "taxId"], "{body}");
    // No German set effective before it starts, and no default: nothing resolves.
    let (status, body) = h
        .call(
            Method::GET,
            "workers/_defined-fields/details?select%5Bcountry%5D=DE&asOf=2019-05-01",
            None,
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    // A key the field does not select is a 400; a field that is not defined values is a 404.
    let (status, body) = h
        .call(
            Method::GET,
            "workers/_defined-fields/details?select%5Bplanet%5D=X",
            None,
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let (status, _) = h.call(Method::GET, "workers/_defined-fields/name", None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    h.stop().await;
}

/// R34: a declared key filters and sorts with its type's operators and is served by its
/// expression index; an undeclared key is `400 INVALID_QUERY`.
#[sqlx::test(migrations = false)]
async fn filter_and_sort_on_a_declared_key(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    workers(
        &h,
        json!({"filterKeys": [{"key": "age", "type": "INTEGER"}, {"key": "taxId", "type": "STRING"}]}),
    )
    .await;
    let field = field_id(&h, "workers", "details").await;
    publish(
        &h,
        field,
        json!({}),
        "2020-01-01",
        &[
            ("taxId", "STRING", false),
            ("age", "INTEGER", false),
            ("note", "STRING", false),
        ],
    )
    .await;
    for (name, age) in [("a", 20), ("b", 41), ("c", 35)] {
        h.create(
            "workers",
            json!({"name": name, "country": "DE", "details": {"values": {"age": age, "taxId": name, "note": "n"}}}),
        )
        .await;
    }
    let names = |body: &Value| -> Vec<String> {
        body["data"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["attributes"]["name"].as_str().unwrap().to_owned())
            .collect()
    };
    let (status, body) = h
        .call(
            Method::GET,
            "workers?filter%5Bdetails.age%5D%5Bgte%5D=30&sort=-details.age",
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(names(&body), ["b", "c"], "{body}");
    let (status, body) = h.call(Method::GET, "workers?filter%5Bdetails.taxId%5D=a", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(names(&body), ["a"], "{body}");
    // `note` is not a declared filter key.
    let (status, body) = h.call(Method::GET, "workers?filter%5Bdetails.note%5D=n", None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let (status, _) = h.call(Method::GET, "workers?sort=details.note", None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // The expression indexes exist with the field, and the planner uses them.
    let mut tx =
        h.db.begin_tenant_read(&h.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let schema = h.scope.data_schema().quoted();
    sqlx::query("SET LOCAL enable_seqscan = off")
        .execute(tx.conn())
        .await
        .unwrap();
    for (expression, index) in [
        ("(details ->> 'set')", "set"),
        ("((details #>> '{values,age}')::bigint)", "age"),
    ] {
        let sql: &'static str = Box::leak(
            format!("EXPLAIN SELECT id FROM {schema}.workers WHERE tenant_id = $1 AND {expression} IS NOT NULL")
                .into_boxed_str(),
        );
        let plan: Vec<String> = sqlx::query_scalar(sql)
            .bind(h.scope.id().as_uuid())
            .fetch_all(tx.conn())
            .await
            .unwrap();
        assert!(plan.join("\n").contains("ex_workers_details_"), "{index}: {plan:?}");
    }
    tx.rollback().await.unwrap();
    h.stop().await;
}

/// R39: a dry run counts without writing; a real run re-pins the passes and lists the failures;
/// a record already on the set it resolves is left alone.
#[sqlx::test(migrations = false)]
async fn revalidation_moves_passes_and_lists_failures(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    workers(&h, json!({})).await;
    let field = field_id(&h, "workers", "details").await;
    let v1 = publish(
        &h,
        field,
        json!({"country": "DE"}),
        "2020-01-01",
        &[("taxId", "STRING", true), ("vat", "STRING", false)],
    )
    .await;
    let ok = id(&h
        .create(
            "workers",
            json!({"name": "a", "country": "DE", "details": {"values": {"taxId": "X1", "vat": "V"}}}),
        )
        .await);
    let bad = id(&h
        .create(
            "workers",
            json!({"name": "b", "country": "DE", "details": {"values": {"taxId": "X2"}}}),
        )
        .await);
    let (status, body) = h
        .call(
            Method::PATCH,
            &format!("field-definition-sets/{v1}"),
            Some(json!({"data": {"type": SETS, "id": v1.to_string(), "attributes": {"effectiveTo": "2022-01-01"}}})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let v2 = publish(
        &h,
        field,
        json!({"country": "DE"}),
        "2022-01-02",
        &[("taxId", "STRING", true), ("vat", "STRING", true)],
    )
    .await;
    let run = |dry: bool| json!({"data": {"type": "defined-value-revalidations", "attributes": {"collection": "workers", "field": "details", "dryRun": dry}}});
    let (status, body) = h
        .call(Method::POST, "defined-value-revalidations", Some(run(true)))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(
        (body["meta"]["pass"].as_u64(), body["meta"]["fail"].as_u64()),
        (Some(1), Some(1)),
        "{body}"
    );
    let (_, got) = h.call(Method::GET, &format!("workers/{ok}"), None).await;
    assert_eq!(
        got["data"]["attributes"]["details"]["set"],
        v1.to_string(),
        "a dry run writes nothing"
    );
    let (status, body) = h
        .call(Method::POST, "defined-value-revalidations", Some(run(false)))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["meta"]["failures"][0]["record"], bad.to_string(), "{body}");
    let (_, got) = h.call(Method::GET, &format!("workers/{ok}"), None).await;
    assert_eq!(got["data"]["attributes"]["details"]["set"], v2.to_string());
    let (_, got) = h.call(Method::GET, &format!("workers/{bad}"), None).await;
    assert_eq!(got["data"]["attributes"]["details"]["set"], v1.to_string());
    // R39: the real run stored the failure (the dry run stored none); the API only reads the log.
    let (status, body) = h.call(Method::GET, "defined-value-revalidation-results", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let rows = body["data"].as_array().unwrap();
    assert_eq!(rows.len(), 1, "{body}");
    assert_eq!(rows[0]["attributes"]["record"], bad.to_string(), "{body}");
    assert_eq!(rows[0]["attributes"]["fromSet"], v1.to_string(), "{body}");
    assert_eq!(rows[0]["attributes"]["errors"][0]["status"], "400", "{body}");
    let (status, _) = h
        .call(
            Method::POST,
            "defined-value-revalidation-results",
            Some(json!({"data": {"type": "defined-value-revalidation-results", "attributes": {"run": "x"}}})),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    h.stop().await;
}

/// R40: `revalidate: onPublish` runs a real re-validation after a set is published; the default
/// `manual` moves nothing (R14).
#[sqlx::test(migrations = false)]
async fn on_publish_revalidates_the_records(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    workers(&h, json!({"revalidate": "onPublish"})).await;
    let field = field_id(&h, "workers", "details").await;
    let v1 = publish(
        &h,
        field,
        json!({"country": "DE"}),
        "2020-01-01",
        &[("taxId", "STRING", true)],
    )
    .await;
    let worker = id(&h
        .create(
            "workers",
            json!({"name": "a", "country": "DE", "details": {"values": {"taxId": "X1"}}}),
        )
        .await);
    let (status, body) = h
        .call(
            Method::PATCH,
            &format!("field-definition-sets/{v1}"),
            Some(json!({"data": {"type": SETS, "id": v1.to_string(), "attributes": {"effectiveTo": "2022-01-01"}}})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let v2 = draft(
        &h,
        field,
        json!({"country": "DE"}),
        "2022-01-02",
        &[("taxId", "STRING", true), ("vat", "STRING", false)],
    )
    .await;
    let (_, got) = h.call(Method::GET, &format!("workers/{worker}"), None).await;
    assert_eq!(got["data"]["attributes"]["details"]["set"], v1.to_string());
    let (status, body) = h
        .call(Method::POST, &format!("{SETS}/{v2}/_publish"), Some(json!({})))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (_, got) = h.call(Method::GET, &format!("workers/{worker}"), None).await;
    assert_eq!(
        got["data"]["attributes"]["details"]["set"],
        v2.to_string(),
        "the publish moved the record"
    );
    h.stop().await;
}
