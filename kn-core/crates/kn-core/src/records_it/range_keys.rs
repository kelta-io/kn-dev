//! Kn-dev spec p2/48 R7, R9: a range key is enforced by the database, so of two overlapping
//! concurrent creates one commits and the other answers `409 RANGE_OVERLAP`.

use super::tree::Tree;
use super::*;

/// `rates` (a plan's periods may not overlap) and the tree.
async fn rates(h: &Harness) -> Tree {
    let fields = json!([
        {"name": "plan", "type": "STRING"},
        {"name": "startsOn", "type": "DATE", "required": true},
        {"name": "endsOn", "type": "DATE"},
    ]);
    let key = json!({"rangeKeys": [{"key": ["plan"], "from": "startsOn", "to": "endsOn"}]});
    h.define_with("rates", fields, key).await.unwrap();
    h.tree().await
}

/// R9: a sequential overlap is `409 RANGE_OVERLAP` naming the fields; adjacent periods stand.
#[sqlx::test(migrations = false)]
async fn overlap_answers_409_naming_the_fields(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let t = rates(&h).await;
    h.at(
        "rates",
        t.a,
        json!({"plan": "p", "startsOn": "2026-01-01", "endsOn": "2026-12-31"}),
    )
    .await;
    h.at(
        "rates",
        t.a,
        json!({"plan": "p", "startsOn": "2027-01-01", "endsOn": "2027-12-31"}),
    )
    .await;
    let a = t.a.to_string();
    let doc = linked(
        json!({"plan": "p", "startsOn": "2026-12-31", "endsOn": "2026-12-31"}),
        &[("orgNode", "org-nodes", Some(a.as_str()))],
    );
    let (status, body) = h.call(Method::POST, "rates", Some(doc)).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(code(&body), "RANGE_OVERLAP");
    h.stop().await;
}

/// R7: two creates of overlapping periods at the same time: neither sees the other, the
/// constraint refuses the second.
#[sqlx::test(migrations = false)]
async fn overlap_race_one_commits_one_409(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let t = rates(&h).await;
    let actor = h.actor();
    let request = Request::testing(&actor, None, None);
    let mut first =
        h.db.begin_tenant(&h.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let rates = h
        .engine
        .resolve(&mut first, "rates", Fresh::Registry)
        .await
        .unwrap()
        .collection;
    let body =
        record(json!({"plan": "p", "startsOn": "2026-01-01", "endsOn": "2026-12-31", "orgNode": t.a.to_string()}));
    let written = h.engine.create(&mut first, &request, &rates, body).await.unwrap();
    let (db, scope, engine) = (h.db.clone(), h.scope.clone(), h.engine.clone());
    let a = t.a;
    let second = tokio::spawn(async move {
        let request = Request::testing(&actor, None, None);
        let mut tx = db.begin_tenant(&scope, kn_db::NodeBinding::root("test")).await.unwrap();
        let rates = engine
            .resolve(&mut tx, "rates", Fresh::Registry)
            .await
            .unwrap()
            .collection;
        let body =
            record(json!({"plan": "p", "startsOn": "2026-06-01", "endsOn": "2027-06-01", "orgNode": a.to_string()}));
        engine
            .create(&mut tx, &request, &rates, body)
            .await
            .map(|_| ())
            .map_err(|e| format!("{e:?}"))
    });
    tokio::time::sleep(Duration::from_millis(300)).await;
    h.commit(first, written.pending, false).await;
    let refused = second.await.unwrap().unwrap_err();
    assert!(refused.contains("RangeOverlap"), "{refused}");
    // Another node holds the same period: node scope, so it stands.
    h.at(
        "rates",
        t.b,
        json!({"plan": "p", "startsOn": "2026-06-01", "endsOn": "2027-06-01"}),
    )
    .await;
    h.stop().await;
}
