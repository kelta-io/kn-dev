//! Kn-dev spec p9/03 R31: a unique key holds per node unless its scope is `tenant`.

use super::tree::Tree;
use super::*;

/// `gadgets` (`name` unique per node) and the tree.
async fn gadgets(h: &Harness) -> Tree {
    h.define("gadgets", Some("name"), gadget_fields(), true).await;
    h.tree().await
}

/// R31: a key of scope `tenant` holds tenant-wide; the default scope holds per node.
#[sqlx::test(migrations = false)]
async fn tenant_scope_is_tenant_wide(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let t = h.tree().await;
    let fields = json!([{"name": "name", "type": "STRING"}, {"name": "code", "type": "STRING"}]);
    let tenant = json!({"uniqueConstraints": [{"fields": ["code"], "scope": "tenant"}]});
    h.define_with("wide", fields.clone(), tenant).await.unwrap();
    let node = json!({"uniqueConstraints": [{"fields": ["code"]}]});
    h.define_with("narrow", fields, node).await.unwrap();
    h.at("wide", t.a, json!({"name": "a", "code": "x"})).await;
    h.at("narrow", t.a, json!({"name": "a", "code": "x"})).await;
    h.at("narrow", t.b, json!({"name": "b", "code": "x"})).await;
    let b = t.b.to_string();
    let doc = linked(
        json!({"name": "b", "code": "x"}),
        &[("orgNode", "org-nodes", Some(b.as_str()))],
    );
    let (status, body) = h.call(Method::POST, "wide", Some(doc)).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(code(&body), "UNIQUE_VIOLATION");
    let a = t.a.to_string();
    let doc = linked(
        json!({"name": "a2", "code": "x"}),
        &[("orgNode", "org-nodes", Some(a.as_str()))],
    );
    let (status, body) = h.call(Method::POST, "narrow", Some(doc)).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(code(&body), "UNIQUE_VIOLATION");
    h.stop().await;
}

/// R31 (reviewer S5): a move into a node that already holds the value is refused; a duplicate
/// the validator sees is `400 unique`.
#[sqlx::test(migrations = false)]
async fn move_into_a_holding_node_is_refused(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let t = gadgets(&h).await;
    h.at("gadgets", t.a, json!({"name": "x"})).await;
    let on_b = h.at("gadgets", t.b, json!({"name": "x"})).await;
    let a = t.a.to_string();
    let doc = linked(json!({}), &[("orgNode", "org-nodes", Some(a.as_str()))]);
    let (status, body) = h.call(Method::PATCH, &format!("gadgets/{on_b}"), Some(doc)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        Harness::errors_of(&body),
        [("unique".to_owned(), "/data/attributes/name".to_owned())]
    );
    assert_eq!(h.node_of("gadgets", &on_b).await, json!(t.b.to_string()));
    h.stop().await;
}

/// R31 (reviewer S5): the unique validator looks at the record's own node only, for a root
/// writer and for a writer below it.
#[sqlx::test(migrations = false)]
async fn validator_filters_by_scope(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let t = gadgets(&h).await;
    h.at("gadgets", t.a, json!({"name": "x"})).await;
    h.at("gadgets", t.b, json!({"name": "x"})).await;
    let a = t.a.to_string();
    let doc = linked(json!({"name": "x"}), &[("orgNode", "org-nodes", Some(a.as_str()))]);
    let (status, body) = h.call(Method::POST, "gadgets", Some(doc.clone())).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        Harness::errors_of(&body),
        [("unique".to_owned(), "/data/attributes/name".to_owned())]
    );
    h.bind(Some(t.a));
    let (status, body) = h
        .call(Method::POST, "gadgets", Some(document(json!({"name": "x"}))))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    h.bind(Some(t.a1));
    let (status, body) = h
        .call(Method::POST, "gadgets", Some(document(json!({"name": "x"}))))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    h.stop().await;
}

/// R31: two creates of one value at one node at the same time: the validator sees neither, the
/// index refuses the second with `409 UNIQUE_VIOLATION`; at another node both stand.
#[sqlx::test(migrations = false)]
async fn race_reaches_the_index(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let t = gadgets(&h).await;
    let actor = h.actor();
    let request = Request::testing(&actor, None, None);
    let mut first =
        h.db.begin_tenant(&h.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let gadgets = h
        .engine
        .resolve(&mut first, "gadgets", Fresh::Registry)
        .await
        .unwrap()
        .collection;
    let body = record(json!({"name": "x", "orgNode": t.a.to_string()}));
    let written = h.engine.create(&mut first, &request, &gadgets, body).await.unwrap();
    let (db, scope, engine) = (h.db.clone(), h.scope.clone(), h.engine.clone());
    let a = t.a;
    let second = tokio::spawn(async move {
        let request = Request::testing(&actor, None, None);
        let mut tx = db.begin_tenant(&scope, kn_db::NodeBinding::root("test")).await.unwrap();
        let gadgets = engine
            .resolve(&mut tx, "gadgets", Fresh::Registry)
            .await
            .unwrap()
            .collection;
        let body = record(json!({"name": "x", "orgNode": a.to_string()}));
        engine
            .create(&mut tx, &request, &gadgets, body)
            .await
            .map(|_| ())
            .map_err(|e| format!("{e:?}"))
    });
    tokio::time::sleep(Duration::from_millis(300)).await;
    h.commit(first, written.pending, false).await;
    let refused = second.await.unwrap().unwrap_err();
    assert!(
        refused.contains("UNIQUE_VIOLATION") || refused.contains("Unique"),
        "{refused}"
    );
    h.at("gadgets", t.b, json!({"name": "x"})).await;
    h.stop().await;
}
