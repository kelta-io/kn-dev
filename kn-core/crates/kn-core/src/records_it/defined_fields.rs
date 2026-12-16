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
