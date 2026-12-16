//! Kn-dev spec p10/04 R24-R28 on a migrated database: a number series with a scope, without gaps.

use super::*;

fn code(body: &Value) -> String {
    body["errors"][0]["code"].as_str().unwrap_or_default().to_owned()
}

/// `docs` numbered per `entity`, gapless.
async fn docs(h: &Harness, gapless: bool) {
    let id = h
        .define(
            "docs",
            None,
            json!([{"name": "entity", "type": "STRING"}, {"name": "memo", "type": "STRING"}]),
            true,
        )
        .await;
    let body = json!({"collectionId": id.to_string(), "name": "number", "fieldType": "AUTO_NUMBER",
        "autoNumber": {"prefix": "D-", "padding": 3, "startValue": 1, "gapless": gapless,
                       "scope": {"field": "entity"}}});
    super::rollups::add_field(h, body, true).await;
}

/// R25, R28: each scope value counts from `startValue` on its own; a missing scope value is
/// `400 seriesScopeRequired`, and the number is kept by an update.
#[sqlx::test(migrations = false)]
async fn scopes_count_independently_and_a_missing_scope_is_refused(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    docs(&h, false).await;
    let a1 = h.create("docs", json!({"entity": "a"})).await;
    let b1 = h.create("docs", json!({"entity": "b"})).await;
    let a2 = h.create("docs", json!({"entity": "A"})).await;
    let a3 = h.create("docs", json!({"entity": "a"})).await;
    assert_eq!(a1["attributes"]["number"], "D-001");
    assert_eq!(b1["attributes"]["number"], "D-001");
    // The scope key is the text of the value, lower-cased: `A` joins `a`.
    assert_eq!(a2["attributes"]["number"], "D-002");
    assert_eq!(a3["attributes"]["number"], "D-003");
    let (status, body) = h.call(Method::POST, "docs", Some(document(json!({"memo": "x"})))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(code(&body), "seriesScopeRequired");
    // A refused write took no number.
    let a4 = h.create("docs", json!({"entity": "a"})).await;
    assert_eq!(a4["attributes"]["number"], "D-004");
    // The scope of a numbered record is immutable.
    let id = super::id(&a1);
    let (status, body) = h
        .call(
            Method::PATCH,
            &format!("docs/{id}"),
            Some(document(json!({"entity": "b"}))),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(code(&body), "immutable");
    h.stop().await;
}

/// R27: a numbered record of a gapless series is never deleted.
#[sqlx::test(migrations = false)]
async fn a_gapless_number_is_retained(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    docs(&h, true).await;
    let a1 = h.create("docs", json!({"entity": "a"})).await;
    let id = super::id(&a1);
    let (status, body) = h.call(Method::DELETE, &format!("docs/{id}"), None).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(code(&body), "NUMBER_RETAINED");
    h.stop().await;
}

/// R28: concurrent writers of three scopes get every number once, in no gap, and the writes a
/// third rolled back after stage 9 gave theirs back.
#[sqlx::test(migrations = false)]
async fn no_gap_no_duplicate_under_rollback_and_concurrency(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    docs(&h, false).await;
    let mut tasks = Vec::new();
    for i in 0..30usize {
        let (db, scope, engine) = (h.db.clone(), h.scope.clone(), h.engine.clone());
        let actor = h.actor();
        tasks.push(tokio::spawn(async move {
            let request = Request::testing(&actor, None, None);
            let mut tx = db.begin_tenant(&scope, kn_db::NodeBinding::root("test")).await.unwrap();
            let docs = engine
                .resolve(&mut tx, "docs", Fresh::Registry)
                .await
                .unwrap()
                .collection;
            let entity = ["a", "b", "c"][i % 3];
            let body = record(json!({"entity": entity}));
            let written = engine.create(&mut tx, &request, &docs, body).await.unwrap();
            let number = written.record["number"].as_str().unwrap().to_owned();
            if (i / 3) % 3 == 2 {
                tx.rollback().await.unwrap();
                return None;
            }
            tx.commit().await.unwrap();
            Some((entity, number))
        }));
    }
    let mut taken: Vec<(&str, String)> = Vec::new();
    for task in tasks {
        if let Some(entry) = task.await.unwrap() {
            taken.push(entry);
        }
    }
    for entity in ["a", "b", "c"] {
        let mut numbers: Vec<&String> = taken.iter().filter(|(e, _)| *e == entity).map(|(_, n)| n).collect();
        numbers.sort();
        let expected: Vec<String> = (1..=numbers.len()).map(|n| format!("D-{n:03}")).collect();
        assert_eq!(numbers, expected.iter().collect::<Vec<_>>(), "scope {entity}");
    }
    h.stop().await;
}
