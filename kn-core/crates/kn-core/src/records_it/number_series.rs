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

/// R28: 60 concurrent writers of three scopes get every number once, in no gap, and the writes a
/// third rolled back after stage 9 gave theirs back.
#[sqlx::test(migrations = false)]
async fn no_gap_no_duplicate_under_rollback_and_60_concurrent_issues(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    docs(&h, false).await;
    let mut tasks = Vec::new();
    for i in 0..60usize {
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

/// R29: a write that takes two series takes their counters in one sorted order, so concurrent
/// writers of the same two series never wait on each other in a cycle.
#[sqlx::test(migrations = false)]
async fn two_series_in_sorted_order_do_not_deadlock(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let id = h
        .define("pairs", None, json!([{"name": "memo", "type": "STRING"}]), true)
        .await;
    for (name, prefix) in [("second", "B-"), ("first", "A-")] {
        let body = json!({"collectionId": id.to_string(), "name": name, "fieldType": "AUTO_NUMBER",
            "autoNumber": {"prefix": prefix, "padding": 3, "startValue": 1, "gapless": true}});
        super::rollups::add_field(&h, body, true).await;
    }
    let mut tasks = Vec::new();
    for _ in 0..20usize {
        let (db, scope, engine) = (h.db.clone(), h.scope.clone(), h.engine.clone());
        let actor = h.actor();
        tasks.push(tokio::spawn(async move {
            let request = Request::testing(&actor, None, None);
            let mut tx = db.begin_tenant(&scope, kn_db::NodeBinding::root("test")).await.unwrap();
            let pairs = engine
                .resolve(&mut tx, "pairs", Fresh::Registry)
                .await
                .unwrap()
                .collection;
            let written = engine
                .create(&mut tx, &request, &pairs, record(json!({"memo": "x"})))
                .await
                .unwrap();
            tx.commit().await.unwrap();
            (
                written.record["first"].as_str().unwrap().to_owned(),
                written.record["second"].as_str().unwrap().to_owned(),
            )
        }));
    }
    let mut firsts = Vec::new();
    let mut seconds = Vec::new();
    for task in tasks {
        let (first, second) = tokio::time::timeout(std::time::Duration::from_secs(60), task)
            .await
            .expect("no deadlock: every writer finished")
            .unwrap();
        firsts.push(first);
        seconds.push(second);
    }
    firsts.sort();
    seconds.sort();
    let expect = |prefix: &str| (1..=20).map(|n| format!("{prefix}{n:03}")).collect::<Vec<_>>();
    assert_eq!(firsts, expect("A-"));
    assert_eq!(seconds, expect("B-"));
    h.stop().await;
}

/// `docs` numbered at issue: `status = "issued"` is the condition, per `entity` when `scoped`.
async fn issued(h: &Harness, scoped: bool, gapless: bool) {
    let id = h
        .define(
            "docs",
            None,
            json!([{"name": "entity", "type": "STRING"}, {"name": "status", "type": "STRING"}, {"name": "memo", "type": "STRING"}]),
            true,
        )
        .await;
    let mut number = json!({"prefix": "I-", "padding": 3, "startValue": 1, "gapless": gapless,
                            "assignWhen": "status = \"issued\""});
    if scoped {
        number["scope"] = json!({"field": "entity"});
    }
    let body =
        json!({"collectionId": id.to_string(), "name": "number", "fieldType": "AUTO_NUMBER", "autoNumber": number});
    super::rollups::add_field(h, body, true).await;
}

async fn patch(h: &Harness, id: impl std::fmt::Display, attributes: Value) -> Value {
    let (status, body) = h
        .call(Method::PATCH, &format!("docs/{id}"), Some(document(attributes)))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body["data"].clone()
}

/// R26: a draft takes no number, the issuing write takes the next, a later change never reassigns,
/// a refused write takes none, and a record issued at create is numbered at create.
#[sqlx::test(migrations = false)]
async fn a_number_is_assigned_when_the_record_is_issued(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    issued(&h, false, false).await;
    let first = h.create("docs", json!({"status": "draft"})).await;
    let second = h.create("docs", json!({"status": "draft"})).await;
    assert!(first["attributes"]["number"].is_null(), "{first}");
    let (one, two) = (super::id(&first), super::id(&second));
    // A write that leaves the condition false takes none.
    let kept = patch(&h, &one, json!({"memo": "x"})).await;
    assert!(kept["attributes"]["number"].is_null());
    // Issued out of order: the numbers follow the issuing writes.
    assert_eq!(
        patch(&h, &two, json!({"status": "issued"})).await["attributes"]["number"],
        "I-001"
    );
    assert_eq!(
        patch(&h, &one, json!({"status": "issued"})).await["attributes"]["number"],
        "I-002"
    );
    // Never cleared, never reassigned.
    assert_eq!(
        patch(&h, &one, json!({"status": "void"})).await["attributes"]["number"],
        "I-002"
    );
    assert_eq!(
        patch(&h, &one, json!({"status": "issued"})).await["attributes"]["number"],
        "I-002"
    );
    // A create that is already issued is numbered at create; deleting a draft left no gap.
    let (three, four) = (
        h.create("docs", json!({"status": "issued"})).await,
        h.create("docs", json!({"status": "draft"})).await,
    );
    assert_eq!(three["attributes"]["number"], "I-003");
    let (status, body) = h
        .call(Method::DELETE, &format!("docs/{}", super::id(&four)), None)
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    h.stop().await;
}

/// R26: a condition that is not a BOOLEAN over the collection is refused at save.
#[sqlx::test(migrations = false)]
async fn an_assign_when_that_is_not_a_condition_is_refused(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let id = h
        .define("docs", None, json!([{"name": "status", "type": "STRING"}]), true)
        .await;
    for expression in ["status", "ISCHANGED(status)", "nothere = 1"] {
        let body = json!({"collectionId": id.to_string(), "name": "number", "fieldType": "AUTO_NUMBER",
            "autoNumber": {"assignWhen": expression}});
        let (status, answer) = h.call(Method::POST, "fields", Some(document(body))).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{expression}: {answer}");
    }
    h.stop().await;
}

/// R30: a scope value past `records.auto-number.max-scopes-per-field` is `409`; a known scope still
/// counts.
#[sqlx::test(migrations = false)]
async fn scope_values_are_bounded(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::with(pool, connect, &[("records.auto-number.max-scopes-per-field", "2")]).await;
    docs(&h, false).await;
    h.create("docs", json!({"entity": "a"})).await;
    h.create("docs", json!({"entity": "b"})).await;
    let (status, body) = h
        .call(Method::POST, "docs", Some(document(json!({"entity": "c"}))))
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(code(&body), "SERIES_SCOPES_EXCEEDED");
    let again = h.create("docs", json!({"entity": "a"})).await;
    assert_eq!(again["attributes"]["number"], "D-002");
    h.stop().await;
}

/// R27d: a platform write may supply a number of a gapless series only past its counter, and the
/// counter moves to it; the next ordinary number follows.
#[sqlx::test(migrations = false)]
async fn a_supplied_number_must_be_past_the_counter(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    docs(&h, true).await;
    h.create("docs", json!({"entity": "a"})).await;
    let actor = Actor::Platform(core_metadata::actor::PlatformWriter::TESTING);
    let mut supplied = Vec::new();
    for number in ["D-005", "D-003", "D-005"] {
        let request = Request::testing(&actor, None, None);
        let mut tx =
            h.db.begin_tenant(&h.scope, kn_db::NodeBinding::root("test"))
                .await
                .unwrap();
        let docs = h
            .engine
            .resolve(&mut tx, "docs", Fresh::Registry)
            .await
            .unwrap()
            .collection;
        let body = record(json!({"entity": "a", "number": number}));
        let written = h.engine.create(&mut tx, &request, &docs, body).await;
        match written {
            Ok(done) => {
                supplied.push("ok".to_owned());
                let _ = done;
                tx.commit().await.unwrap();
            }
            Err(error) => {
                supplied.push(format!("{error:?}").chars().take(200).collect());
                tx.rollback().await.unwrap();
            }
        }
    }
    assert_eq!(supplied[0], "ok");
    assert!(supplied[1].contains("NUMBER_NOT_NEXT"), "{}", supplied[1]);
    assert!(supplied[2].contains("NUMBER_NOT_NEXT"), "{}", supplied[2]);
    let next = h.create("docs", json!({"entity": "a"})).await;
    assert_eq!(next["attributes"]["number"], "D-006");
    h.stop().await;
}
