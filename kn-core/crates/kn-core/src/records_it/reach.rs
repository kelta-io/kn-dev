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
    assert!(
        h.engine
            .get(&mut tx, &gadgets, &gadgets.prefixes.wire(gadgets.name(), &a), &scope)
            .await
            .is_ok()
    );
    assert!(
        h.engine
            .get(&mut tx, &gadgets, &gadgets.prefixes.wire(gadgets.name(), &b), &scope)
            .await
            .is_err(),
        "get"
    );
    let renamed = record(json!({"size": 9}));
    let updated = h
        .engine
        .update(
            &mut tx,
            &request,
            &gadgets,
            &gadgets.prefixes.wire(gadgets.name(), &b),
            renamed,
            None,
            &[],
        )
        .await;
    assert!(updated.is_err(), "update");
    let options = DeleteOptions {
        if_match: None,
        confirmed: true,
        cascade_max: 100,
        conditions: &[],
    };
    assert!(
        h.engine
            .delete(
                &mut tx,
                &request,
                &gadgets,
                &gadgets.prefixes.wire(gadgets.name(), &b),
                options
            )
            .await
            .is_err(),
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

/// Kn-dev spec p9/05 R9, R12, R13, R15: at a node, `_aggregate` counts only the reach, a
/// record's history, version and diff answer only in the reach (one out of it is `404`, as a
/// missing one), and the collection's history is never all-row.
#[sqlx::test(migrations = false)]
async fn surfaces_read_only_the_reach(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let id = h.define("gadgets", Some("name"), gadget_fields(), true).await;
    h.system_update(core_model::kernel::COLLECTIONS, id, json!({"trackHistory": true}), true)
        .await;
    let t = h.tree().await;
    for (name, node) in [("r", t.root), ("a", t.a), ("a1", t.a1), ("b", t.b)] {
        h.at("gadgets", node, json!({"name": name})).await;
    }
    let (_, body) = h.call(Method::GET, "gadgets?filter[name]=b", None).await;
    let b = body["data"][0]["id"].as_str().unwrap().to_owned();
    let (_, body) = h.call(Method::GET, "gadgets?filter[name]=a1", None).await;
    let a1 = body["data"][0]["id"].as_str().unwrap().to_owned();
    for (id, size) in [(&b, 2), (&a1, 3)] {
        let (status, body) = h
            .call(
                Method::PATCH,
                &format!("gadgets/{id}"),
                Some(document(json!({"size": size}))),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }
    let total = |body: &Value| -> Vec<(String, i64)> {
        body["data"]["attributes"]["groups"]
            .as_array()
            .unwrap()
            .iter()
            .map(|g| {
                (
                    g["key"]["name"].as_str().unwrap().to_owned(),
                    g["count"].as_i64().unwrap(),
                )
            })
            .collect()
    };
    let (status, body) = h.call(Method::GET, "gadgets/_aggregate?groupBy=name", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(total(&body).len(), 4, "the root counts every record: {body}");

    h.bind(Some(t.a));
    let (status, body) = h.call(Method::GET, "gadgets/_aggregate?groupBy=name", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let mut groups = total(&body);
    groups.sort();
    assert_eq!(groups, [("a".to_owned(), 1), ("a1".to_owned(), 1)], "{body}");
    let (status, body) = h.call(Method::GET, "gadgets/_aggregate", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["attributes"]["groups"][0]["count"], 2, "{body}");

    for path in [
        format!("gadgets/{a1}/_history"),
        format!("gadgets/{a1}/_history/1"),
        format!("gadgets/{a1}/_diff?fromVersion=1&toVersion=current"),
    ] {
        let (status, body) = h.call(Method::GET, &path, None).await;
        assert_eq!(status, StatusCode::OK, "{path}: {body}");
    }
    for path in [
        format!("gadgets/{b}/_history"),
        format!("gadgets/{b}/_history/1"),
        format!("gadgets/{b}/_diff?fromVersion=1&toVersion=current"),
    ] {
        let (status, body) = h.call(Method::GET, &path, None).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{path}: {body}");
    }
    // R13: a node's scope is never all-row (the gate refuses it first in the stack).
    let (status, body) = h.call(Method::GET, "gadgets/_history", None).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    h.stop().await;
}

/// Kn-dev spec p9/05 R1, R9, R12: with row-level security off, the statements alone keep a
/// node's `_aggregate` and record history to its reach.
#[sqlx::test(migrations = false)]
async fn surfaces_isolate_under_predicate_only(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let t = gadgets(&h).await;
    let (_, body) = h.call(Method::GET, "gadgets?filter[name]=b", None).await;
    let b = body["data"][0]["id"].as_str().unwrap().to_owned();
    let (_, body) = h.call(Method::GET, "gadgets?filter[name]=a", None).await;
    let a = body["data"][0]["id"].as_str().unwrap().to_owned();
    let mut tx = kn_db::testing::predicate_only_tx(&h.db, &h.scope, kn_db::NodeBinding::node(t.a))
        .await
        .unwrap();
    let gadgets = h
        .engine
        .resolve(&mut tx, "gadgets", Fresh::Registry)
        .await
        .unwrap()
        .collection;
    let scope = ReadScope::testing_all().with_reach(Reach::Nodes(vec![t.a, t.a1].into()));
    let query = core_query::aggregate::AggregateQuery {
        filters: Vec::new(),
        group_by: Vec::new(),
        measures: Vec::new(),
        canonical: Vec::new(),
        bucket: None,
        money_codes: Default::default(),
        money_rounding: core_catalogs::money::RoundingMode::HalfEven,
    };
    let groups = h
        .engine
        .aggregate(&mut tx, &gadgets, &query, &scope, 100, 2)
        .await
        .unwrap();
    assert_eq!(groups.iter().map(|g| g.count).sum::<u64>(), 2);
    let page = Page {
        number: 1,
        size: 10,
        requested: None,
    };
    assert!(
        h.engine
            .history(
                &mut tx,
                &gadgets,
                &gadgets.prefixes.wire(gadgets.name(), &a),
                &page,
                &scope
            )
            .await
            .is_ok()
    );
    assert!(
        h.engine
            .history(
                &mut tx,
                &gadgets,
                &gadgets.prefixes.wire(gadgets.name(), &b),
                &page,
                &scope
            )
            .await
            .is_err(),
        "history out of reach"
    );
    tx.rollback().await.unwrap();
    h.stop().await;
}

/// Kn-dev spec p9/05 R26: `list_view` is `root-write`: a binding below the root writes only
/// personal rows (`owner_id` set), whatever the application asks; the root writes shared ones.
#[sqlx::test(migrations = false)]
async fn root_write_refuses_a_node_write(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let t = gadgets(&h).await;
    let tenant = h.scope.id().as_uuid();
    let collection: Uuid = {
        let mut admin = h.tdb.admin().await;
        sqlx::query_scalar("SELECT id FROM collection WHERE tenant_id = $1 AND name = 'gadgets'")
            .bind(tenant)
            .fetch_one(&mut admin)
            .await
            .unwrap()
    };
    let insert = |owner: Option<Uuid>, name: &'static str| {
        sqlx::query(
            "INSERT INTO list_view (id, tenant_id, collection_id, name, display_name, columns, owner_id, updated_at) \
             VALUES (gen_random_uuid(), $1, $2, $3, $3, '[]', $4, now())",
        )
        .bind(tenant)
        .bind(collection)
        .bind(name)
        .bind(owner)
    };
    // A node writes no shared row, through any statement.
    let mut tx =
        h.db.begin_tenant(&h.scope, kn_db::NodeBinding::node(t.a))
            .await
            .unwrap();
    let refused = insert(None, "shared-at-node").execute(tx.conn()).await.unwrap_err();
    assert!(refused.to_string().contains("row-level security"), "{refused}");
    tx.rollback().await.unwrap();
    // The root does.
    let mut tx =
        h.db.begin_tenant(&h.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    insert(None, "shared").execute(tx.conn()).await.unwrap();
    tx.commit().await.unwrap();
    // A node reads the shared row, and may neither change nor delete it.
    let mut tx =
        h.db.begin_tenant(&h.scope, kn_db::NodeBinding::node(t.a))
            .await
            .unwrap();
    let read: i64 = sqlx::query_scalar("SELECT count(*) FROM list_view WHERE owner_id IS NULL")
        .fetch_one(tx.conn())
        .await
        .unwrap();
    assert_eq!(read, 1, "reads are not restricted");
    let updated = sqlx::query("UPDATE list_view SET display_name = 'x' WHERE owner_id IS NULL")
        .execute(tx.conn())
        .await
        .unwrap();
    assert_eq!(updated.rows_affected(), 0, "update");
    let deleted = sqlx::query("DELETE FROM list_view WHERE owner_id IS NULL")
        .execute(tx.conn())
        .await
        .unwrap();
    assert_eq!(deleted.rows_affected(), 0, "delete");
    tx.rollback().await.unwrap();
    // Kn-dev spec p9/13 R3: `ui_hierarchy` is `root-write` with no personal column: a node
    // writes no row, reads every one.
    let hierarchy = |name: &'static str| {
        sqlx::query(
            "INSERT INTO ui_hierarchy (id, tenant_id, name, display_name, levels) \
             VALUES (gen_random_uuid(), $1, $2, $2, '[]')",
        )
        .bind(tenant)
        .bind(name)
    };
    let mut tx =
        h.db.begin_tenant(&h.scope, kn_db::NodeBinding::node(t.a))
            .await
            .unwrap();
    let refused = hierarchy("tree-at-node").execute(tx.conn()).await.unwrap_err();
    assert!(refused.to_string().contains("row-level security"), "{refused}");
    tx.rollback().await.unwrap();
    let mut tx =
        h.db.begin_tenant(&h.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    hierarchy("tree").execute(tx.conn()).await.unwrap();
    tx.commit().await.unwrap();
    let mut tx =
        h.db.begin_tenant(&h.scope, kn_db::NodeBinding::node(t.a))
            .await
            .unwrap();
    let read: i64 = sqlx::query_scalar("SELECT count(*) FROM ui_hierarchy WHERE name = 'tree'")
        .fetch_one(tx.conn())
        .await
        .unwrap();
    assert_eq!(read, 1, "a hierarchy is read at a node");
    let updated = sqlx::query("UPDATE ui_hierarchy SET display_name = 'x' WHERE name = 'tree'")
        .execute(tx.conn())
        .await
        .unwrap();
    assert_eq!(updated.rows_affected(), 0, "hierarchy update");
    let deleted = sqlx::query("DELETE FROM ui_hierarchy WHERE name = 'tree'")
        .execute(tx.conn())
        .await
        .unwrap();
    assert_eq!(deleted.rows_affected(), 0, "hierarchy delete");
    tx.rollback().await.unwrap();
    h.stop().await;
}

/// Kn-dev spec p9/05 R26: a binding below the root still writes its own personal rows.
#[sqlx::test(migrations = false)]
async fn root_write_admits_personal_rows(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let t = gadgets(&h).await;
    let tenant = h.scope.id().as_uuid();
    let mut admin = h.tdb.admin().await;
    let collection: Uuid = sqlx::query_scalar("SELECT id FROM collection WHERE tenant_id = $1 AND name = 'gadgets'")
        .bind(tenant)
        .fetch_one(&mut admin)
        .await
        .unwrap();
    let owner: Uuid = sqlx::query_scalar("SELECT id FROM platform_user WHERE tenant_id = $1 LIMIT 1")
        .bind(tenant)
        .fetch_one(&mut admin)
        .await
        .unwrap();
    drop(admin);
    let mut tx =
        h.db.begin_tenant(&h.scope, kn_db::NodeBinding::node(t.a))
            .await
            .unwrap();
    let id: Uuid = sqlx::query_scalar(
        "INSERT INTO list_view (id, tenant_id, collection_id, name, display_name, columns, owner_id, updated_at) \
         VALUES (gen_random_uuid(), $1, $2, 'mine', 'Mine', '[]', $3, now()) RETURNING id",
    )
    .bind(tenant)
    .bind(collection)
    .bind(owner)
    .fetch_one(tx.conn())
    .await
    .unwrap();
    let updated = sqlx::query("UPDATE list_view SET display_name = 'Mine too' WHERE id = $1")
        .bind(id)
        .execute(tx.conn())
        .await
        .unwrap();
    assert_eq!(updated.rows_affected(), 1);
    // Turning a personal row shared is refused.
    let shared = sqlx::query("UPDATE list_view SET owner_id = NULL WHERE id = $1")
        .bind(id)
        .execute(tx.conn())
        .await;
    assert!(shared.is_err(), "a personal row made shared");
    tx.rollback().await.unwrap();
    let mut tx =
        h.db.begin_tenant(&h.scope, kn_db::NodeBinding::node(t.a))
            .await
            .unwrap();
    sqlx::query(
        "INSERT INTO list_view (id, tenant_id, collection_id, name, display_name, columns, owner_id, updated_at) \
         VALUES ($1, $2, $3, 'mine', 'Mine', '[]', $4, now())",
    )
    .bind(id)
    .bind(tenant)
    .bind(collection)
    .bind(owner)
    .execute(tx.conn())
    .await
    .unwrap();
    let deleted = sqlx::query("DELETE FROM list_view WHERE id = $1")
        .bind(id)
        .execute(tx.conn())
        .await
        .unwrap();
    assert_eq!(deleted.rows_affected(), 1, "a node deletes its own row");
    tx.rollback().await.unwrap();
    h.stop().await;
}

/// Kn-dev spec p9/05 R3: at a node, the surfaces' statements are never prepared as named
/// statements: the aggregate, the hierarchy walk and its truncated probe, the readable check (a
/// history check's too), the label re-read and the search branch. Run on a fresh pool, so the
/// session has prepared nothing before.
#[sqlx::test(migrations = false)]
async fn surface_statements_are_unnamed(pool: PgPoolOptions, connect: PgConnectOptions) {
    use core_search::backend::{Branch, PgBackend, SearchBackend as _, SearchPlan};
    let h = Harness::new(pool, connect).await;
    let (collection_id, fields) = super::search::tickets(&h).await;
    super::hierarchy::add_field(
        &h,
        json!({"collectionId": collection_id.to_string(), "name": "parent", "fieldType": "LOOKUP",
               "referenceTarget": "tickets", "hierarchical": true}),
    )
    .await
    .unwrap();
    let t = h.tree().await;
    let top = h.at("tickets", t.a1, json!({"subject": "delta top"})).await;
    let under = h
        .at_linked(
            "tickets",
            t.a,
            json!({"subject": "delta under"}),
            &[("parent", "tickets", Some(&top))],
        )
        .await;
    let under_id = crate::testing::parse_any(&under).unwrap();
    for id in [&top, &under] {
        super::search::index(&h, crate::testing::parse_any(id).unwrap()).await;
    }
    let db = h.tdb.db();
    let mut tx = db
        .begin_tenant_read(&h.scope, kn_db::NodeBinding::node(t.a))
        .await
        .unwrap();
    let tickets = h
        .engine
        .resolve(&mut tx, "tickets", Fresh::Registry)
        .await
        .unwrap()
        .collection;
    let scope = ReadScope::testing_all().with_reach(Reach::Nodes(vec![t.a, t.a1].into()));
    let params = vec![(
        "filter[parent][descendantOf]".to_owned(),
        tickets.prefixes.wire(tickets.name(), &top),
    )];
    let mut aggregate =
        core_query::aggregate::parse(&params, &tickets, &scope, core_query::aggregate::Limits::new(200, 3)).unwrap();
    core_query::hierarchy::bind(&mut aggregate.filters, scope.conditions(), 32);
    let mut list = core_query::grammar::parse(&params, &tickets, 200).unwrap();
    core_query::hierarchy::bind(&mut list.filters, scope.conditions(), 32);
    let page = Page {
        number: 1,
        size: 10,
        requested: None,
    };
    let plan = SearchPlan::new(
        vec![Branch {
            collection: tickets.clone(),
            id: collection_id,
            fields: fields.values().copied().collect(),
            scope: scope.clone(),
        }],
        "english".into(),
        "delta:*".into(),
    );
    for _ in 0..3 {
        let groups = h
            .engine
            .aggregate(&mut tx, &tickets, &aggregate, &scope, 100, 2)
            .await
            .unwrap();
        assert_eq!(groups.iter().map(|g| g.count).sum::<u64>(), 1, "the walk finds `under`");
        h.engine.list(&mut tx, &tickets, &list, &page).await.unwrap();
        assert!(!h.engine.truncated(&mut tx, &tickets, &list).await.unwrap());
        assert!(h.engine.readable(&mut tx, &tickets, &scope, under_id).await.unwrap());
        h.engine
            .history(
                &mut tx,
                &tickets,
                &tickets.prefixes.wire(tickets.name(), &under),
                &page,
                &scope,
            )
            .await
            .unwrap();
        h.engine
            .labels(&mut tx, &tickets, &scope, &[under_id], None)
            .await
            .unwrap();
        assert_eq!(PgBackend.query(&mut tx, &plan, 10).await.unwrap().len(), 2);
    }
    let named: Vec<String> =
        sqlx::query_scalar("SELECT statement FROM pg_prepared_statements WHERE statement LIKE '%' || $1 || '%'")
            .bind(tickets.table())
            .fetch_all(tx.conn())
            .await
            .unwrap();
    assert!(named.is_empty(), "{named:#?}");
    tx.rollback().await.unwrap();
    h.stop().await;
}
