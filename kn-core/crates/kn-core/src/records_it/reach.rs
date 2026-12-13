//! Kn-dev spec p9/03 R19–R22, C19: what a binding below the root reads.

use core_query::grammar::Reach;
use core_query::pagination::Page;
use core_query::{DeleteOptions, ListQuery};

use super::tree::{Tree, set};
use super::*;

/// `gadgets` with a record named after each node of the tree.
async fn gadgets(h: &Harness) -> Tree {
    h.define("gadgets", Some("name"), gadget_fields(), true).await;
    let t = h.tree().await;
    for (name, node) in [("r", t.root), ("a", t.a), ("a1", t.a1), ("b", t.b)] {
        h.at("gadgets", node, json!({"name": name})).await;
    }
    t
}

/// R20: the reach as an array of at most K nodes and as the closure subquery answer the same
/// rows and counts, at every node.
#[sqlx::test(migrations = false)]
async fn array_and_subquery_agree(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let t = gadgets(&h).await;
    assert_eq!(h.names("gadgets").await, set(["r", "a", "a1", "b"]));
    for node in [t.a, t.a1, t.b] {
        h.bind(Some(node));
        h.reach_max(None);
        let (array, array_count) = (h.names("gadgets").await, h.count("gadgets").await);
        h.reach_max(Some(1));
        let (subquery, subquery_count) = (h.names("gadgets").await, h.count("gadgets").await);
        assert_eq!(array, subquery, "at {node}");
        assert_eq!(array_count, subquery_count, "at {node}");
    }
    h.bind(Some(t.a));
    assert_eq!(h.names("gadgets").await, set(["a", "a1"]));
    h.bind(Some(t.a1));
    assert_eq!(h.names("gadgets").await, set(["a1"]));
    h.stop().await;
}

/// R21: with row-level security off, the statements alone keep a node's transaction to its
/// reach: the list's reach condition, and the point probe of every by-id statement and of the
/// pipeline's reads (get, update, delete, the reference probe).
#[sqlx::test(migrations = false)]
async fn predicate_alone_isolates(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let t = gadgets(&h).await;
    h.define(
        "parts",
        None,
        json!([
            {"name": "name", "type": "STRING"},
            {"name": "gadget", "type": "LOOKUP", "reference": {"collection": "gadgets"}},
        ]),
        true,
    )
    .await;
    let (status, body) = h.call(Method::GET, "gadgets?filter[name]=b", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let b = body["data"][0]["id"].as_str().unwrap().to_owned();
    let (_, body) = h.call(Method::GET, "gadgets?filter[name]=a", None).await;
    let a = body["data"][0]["id"].as_str().unwrap().to_owned();

    let actor = h.actor();
    let request = Request::testing(&actor, None, None);
    let mut tx = kn_db::testing::predicate_only_tx(&h.db, &h.scope, kn_db::NodeBinding::node(t.a))
        .await
        .unwrap();
    let gadgets = h
        .engine
        .resolve(&mut tx, "gadgets", Fresh::Registry)
        .await
        .unwrap()
        .collection;
    let parts = h
        .engine
        .resolve(&mut tx, "parts", Fresh::Registry)
        .await
        .unwrap()
        .collection;
    let reach = Reach::Nodes(vec![t.a, t.a1].into());
    let query = ListQuery {
        filters: vec![Condition::Reach(reach.clone())],
        ..ListQuery::default()
    };
    let page = Page {
        number: 1,
        size: 100,
        requested: None,
    };
    let listed = h.engine.list(&mut tx, &gadgets, &query, &page).await.unwrap();
    let names: BTreeSet<String> = listed
        .records
        .iter()
        .map(|r| r["name"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(names, set(["a", "a1"]));
    assert_eq!(listed.total, 2);

    let scope = ReadScope::testing_all().with_reach(reach);
    assert!(h.engine.get(&mut tx, &gadgets, &a, &scope).await.is_ok());
    assert!(h.engine.get(&mut tx, &gadgets, &b, &scope).await.is_err(), "get");
    let renamed = record(json!({"size": 9}));
    let updated = h
        .engine
        .update(&mut tx, &request, &gadgets, &b, renamed, None, &[])
        .await;
    assert!(updated.is_err(), "update");
    let options = DeleteOptions {
        if_match: None,
        confirmed: true,
        cascade_max: 100,
        conditions: &[],
    };
    assert!(
        h.engine.delete(&mut tx, &request, &gadgets, &b, options).await.is_err(),
        "delete"
    );
    let part = record(json!({"name": "p", "gadget": b}));
    assert!(
        h.engine.create(&mut tx, &request, &parts, part).await.is_err(),
        "reference probe"
    );
    tx.rollback().await.unwrap();

    // The root still holds every record.
    h.bind(None);
    assert_eq!(h.names("gadgets").await, set(["r", "a", "a1", "b"]));
    h.stop().await;
}

/// R21, B3: above K, a write's reach is decided in SQL: a 100-node reach updates and deletes.
#[sqlx::test(migrations = false)]
async fn write_above_k(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let t = gadgets(&h).await;
    for n in 0..98 {
        h.node(&format!("A1-{n}"), "team", t.a).await;
    }
    h.reach_max(Some(64));
    h.bind(Some(t.a));
    let id = h.at("gadgets", t.a1, json!({"name": "deep"})).await;
    assert_eq!(h.names("gadgets").await, set(["a", "a1", "deep"]));
    let (status, body) = h
        .call(
            Method::PATCH,
            &format!("gadgets/{id}"),
            Some(document(json!({"size": 3}))),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = h.call(Method::DELETE, &format!("gadgets/{id}"), None).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    h.stop().await;
}

/// R22: a `node` collection's list and count statements are never prepared as named statements,
/// whatever the binding.
#[sqlx::test(migrations = false)]
async fn collection_statements_are_unnamed(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let t = gadgets(&h).await;
    for binding in [kn_db::NodeBinding::node(t.a), kn_db::NodeBinding::root("test")] {
        let mut tx = h.db.begin_tenant(&h.scope, binding).await.unwrap();
        let gadgets = h
            .engine
            .resolve(&mut tx, "gadgets", Fresh::Registry)
            .await
            .unwrap()
            .collection;
        let page = Page {
            number: 1,
            size: 10,
            requested: None,
        };
        for _ in 0..6 {
            h.engine
                .list(&mut tx, &gadgets, &ListQuery::default(), &page)
                .await
                .unwrap();
        }
        // The list's rows and count (the creates' inserts and probes are not R22's).
        let named: Vec<String> = sqlx::query_scalar(
            "SELECT statement FROM pg_prepared_statements WHERE statement LIKE '%' || $1 || '%' \
             AND statement LIKE 'SELECT%' AND statement NOT LIKE 'SELECT EXISTS%'",
        )
        .bind(gadgets.table())
        .fetch_all(tx.conn())
        .await
        .unwrap();
        assert!(named.is_empty(), "{named:#?}");
        tx.rollback().await.unwrap();
    }
    h.stop().await;
}

/// C19: a node's move is seen by the next request; nothing is cached across requests.
#[sqlx::test(migrations = false)]
async fn a_move_is_seen_by_the_next_request(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let t = gadgets(&h).await;
    h.bind(Some(t.a));
    assert_eq!(h.names("gadgets").await, set(["a", "a1"]));
    h.system_update(core_org_tree::NODES, t.a1, json!({"parent": t.b.to_string()}), false)
        .await;
    assert_eq!(h.names("gadgets").await, set(["a"]));
    h.bind(Some(t.b));
    assert_eq!(h.names("gadgets").await, set(["b", "a1"]));
    h.stop().await;
}
