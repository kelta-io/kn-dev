//! Kn-dev spec p9/03 R25, R28, R29: where a record sits, what it may reference, and a master's
//! children.

use super::tree::Tree;
use super::*;

/// `gadgets` (no records yet) and the tree.
async fn gadgets(h: &Harness) -> Tree {
    h.define("gadgets", Some("name"), gadget_fields(), true).await;
    h.tree().await
}

/// A create of a gadget at `node` in `tx`, through the engine.
async fn create_at(h: &Harness, tx: &mut TenantTx<'_>, node: Uuid) -> Result<core_metadata::Written, String> {
    let actor = h.actor();
    let request = Request::testing(&actor, None, None);
    let gadgets = h
        .engine
        .resolve(tx, "gadgets", Fresh::Registry)
        .await
        .unwrap()
        .collection;
    let body = record(json!({"name": "x", "orgNode": node.to_string()}));
    h.engine
        .create(tx, &request, &gadgets, body)
        .await
        .map_err(|e| format!("{e:?}"))
}

/// The delete of node `node` in its own transaction, committed: the refusal's text.
fn delete_node(h: &Harness, node: Uuid) -> JoinHandle<Result<(), String>> {
    let (db, scope, pipeline, emitter, actor) = (
        h.db.clone(),
        h.scope.clone(),
        h.pipeline.clone(),
        h.emitter.clone(),
        h.actor(),
    );
    tokio::spawn(async move {
        let request = Request::testing(&actor, None, None);
        let nodes = pipeline.registry().get(core_org_tree::NODES).unwrap();
        let mut tx = db.begin_tenant(&scope, kn_db::NodeBinding::root("test")).await.unwrap();
        let written = pipeline
            .delete(&mut Tx::Tenant(&mut tx), &request, nodes, node, true)
            .await
            .map_err(|e| format!("{e:?}"))?;
        emitter.outbox().commit(tx, written.pending).await.unwrap();
        Ok(())
    })
}

/// R25, R30: a create holds its node: a node delete at the same time waits for it and then sees
/// the record.
#[sqlx::test(migrations = false)]
async fn create_waits_for_a_node_delete(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let t = gadgets(&h).await;
    let x = h.node("X", "team", t.a).await;
    let mut tx =
        h.db.begin_tenant(&h.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let written = create_at(&h, &mut tx, x).await.unwrap();
    let delete = delete_node(&h, x);
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert!(!delete.is_finished(), "the delete waits for the create's node lock");
    h.commit(tx, written.pending, false).await;
    let refused = delete.await.unwrap().unwrap_err();
    assert!(refused.contains("IN_USE"), "{refused}");
    h.stop().await;
}

/// R25: a node delete holds the node: a create at the same time waits for it and then finds the
/// node gone.
#[sqlx::test(migrations = false)]
async fn node_delete_sees_a_concurrent_create(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let t = gadgets(&h).await;
    let x = h.node("X", "team", t.a).await;
    let actor = h.actor();
    let request = Request::testing(&actor, None, None);
    let nodes = h.pipeline.registry().get(core_org_tree::NODES).unwrap();
    let mut deleting =
        h.db.begin_tenant(&h.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let written = h
        .pipeline
        .delete(&mut Tx::Tenant(&mut deleting), &request, nodes, x, true)
        .await
        .unwrap();
    let (db, scope) = (h.db.clone(), h.scope.clone());
    let engine = h.engine.clone();
    let create = tokio::spawn(async move {
        let request = Request::testing(&actor, None, None);
        let mut tx = db.begin_tenant(&scope, kn_db::NodeBinding::root("test")).await.unwrap();
        let gadgets = engine
            .resolve(&mut tx, "gadgets", Fresh::Registry)
            .await
            .unwrap()
            .collection;
        let body = record(json!({"name": "x", "orgNode": x.to_string()}));
        engine
            .create(&mut tx, &request, &gadgets, body)
            .await
            .map(|_| ())
            .map_err(|e| format!("{e:?}"))
    });
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert!(!create.is_finished(), "the create waits for the delete's node lock");
    h.commit(deleting, written.pending, false).await;
    let refused = create.await.unwrap().unwrap_err();
    assert!(refused.contains("orgNodeNotInReach"), "{refused}");
    h.stop().await;
}

/// R25: a create at a deleted node is not in reach.
#[sqlx::test(migrations = false)]
async fn create_after_the_node_is_deleted_is_not_in_reach(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let t = gadgets(&h).await;
    let x = h.node("X", "team", t.a).await;
    delete_node(&h, x).await.unwrap().unwrap();
    let x = x.to_string();
    let doc = linked(json!({"name": "x"}), &[("orgNode", "org-nodes", Some(x.as_str()))]);
    let (status, body) = h.call(Method::POST, "gadgets", Some(doc)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        Harness::errors_of(&body),
        [("orgNodeNotInReach".to_owned(), "/data/relationships/orgNode".to_owned())]
    );
    h.stop().await;
}

/// `parts` look up `gadgets`.
async fn parts(h: &Harness) {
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
}

/// R28: the database's foreign key ignores row-level security, so the pipeline's probe is the
/// check: a writer at A cannot reference B's record (a missing record to it).
#[sqlx::test(migrations = false)]
async fn fk_does_not_see_rls(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let t = gadgets(&h).await;
    parts(&h).await;
    let on_b = h.at("gadgets", t.b, json!({"name": "b"})).await;
    h.bind(Some(t.a));
    let doc = linked(json!({"name": "p"}), &[("gadget", "gadgets", Some(on_b.as_str()))]);
    let (status, body) = h.call(Method::POST, "parts", Some(doc)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        Harness::errors_of(&body),
        [("reference".to_owned(), "/data/relationships/gadget".to_owned())]
    );
    h.stop().await;
}

/// R28 (reviewer B2): every node that reads the referencing record reads the target, for every
/// pair of tree settings. Written by the root, so only the record's own node decides.
#[sqlx::test(migrations = false)]
async fn reference_rule_per_tree_settings(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let t = h.tree().await;
    let name = json!([{"name": "name", "type": "STRING"}]);
    let down = json!({"treeScope": "node", "treeReads": "down"});
    let up = json!({"treeScope": "node", "treeReads": "down-and-up"});
    let tenant = json!({"treeScope": "tenant"});
    h.define_with("t_down", name.clone(), down.clone()).await.unwrap();
    h.define_with("t_up", name.clone(), up.clone()).await.unwrap();
    h.define_with("t_ten", name.clone(), tenant.clone()).await.unwrap();
    let fields = json!([
        {"name": "name", "type": "STRING"},
        {"name": "to_down", "type": "LOOKUP", "reference": {"collection": "t_down"}},
        {"name": "to_up", "type": "LOOKUP", "reference": {"collection": "t_up"}},
        {"name": "to_ten", "type": "LOOKUP", "reference": {"collection": "t_ten"}},
    ]);
    h.define_with("s_down", fields.clone(), down).await.unwrap();
    h.define_with("s_up", fields.clone(), up).await.unwrap();
    h.define_with("s_ten", fields, tenant).await.unwrap();
    let mut targets = BTreeMap::new();
    for target in ["t_down", "t_up"] {
        for (label, node) in [("root", t.root), ("a", t.a), ("a1", t.a1), ("b", t.b)] {
            let id = h.at(target, node, json!({"name": label})).await;
            targets.insert((target, label), id);
        }
    }
    let ten = h.at("t_ten", t.root, json!({"name": "root"})).await;

    // (source, its node, field, target collection, target's node, allowed)
    let cases = [
        ("s_down", t.a, "to_down", "t_down", "a1", true),
        ("s_down", t.a, "to_down", "t_down", "a", true),
        ("s_down", t.a, "to_down", "t_down", "root", false),
        ("s_down", t.a, "to_down", "t_down", "b", false),
        ("s_down", t.a, "to_up", "t_up", "a1", true),
        ("s_down", t.a, "to_up", "t_up", "root", true),
        ("s_down", t.a, "to_up", "t_up", "b", false),
        ("s_up", t.a, "to_down", "t_down", "a", false),
        ("s_up", t.a, "to_down", "t_down", "a1", false),
        ("s_up", t.a, "to_up", "t_up", "root", true),
        ("s_up", t.a, "to_up", "t_up", "a", true),
        ("s_up", t.a, "to_up", "t_up", "a1", false),
        ("s_ten", t.root, "to_down", "t_down", "root", false),
        ("s_ten", t.root, "to_up", "t_up", "root", true),
        ("s_ten", t.root, "to_up", "t_up", "a", false),
    ];
    for (source, node, field, target, at, allowed) in cases {
        let id = targets[&(target, at)].clone();
        let node = node.to_string();
        let doc = linked(
            json!({"name": "s"}),
            &[
                ("orgNode", "org-nodes", Some(node.as_str())),
                (field, target, Some(id.as_str())),
            ],
        );
        let (status, body) = h.call(Method::POST, source, Some(doc)).await;
        let case = format!("{source} → {field} at {at}: {body}");
        if allowed {
            assert_eq!(status, StatusCode::CREATED, "{case}");
        } else {
            assert_eq!(status, StatusCode::BAD_REQUEST, "{case}");
            assert_eq!(
                Harness::errors_of(&body),
                [("referenceNotInReach".to_owned(), format!("/data/relationships/{field}"))],
                "{case}"
            );
        }
    }
    // A tenant collection's target is read by every node: always allowed.
    for source in ["s_down", "s_up"] {
        let a = t.a.to_string();
        let doc = linked(
            json!({"name": "s"}),
            &[
                ("orgNode", "org-nodes", Some(a.as_str())),
                ("to_ten", "t_ten", Some(ten.as_str())),
            ],
        );
        let (status, body) = h.call(Method::POST, source, Some(doc)).await;
        assert_eq!(status, StatusCode::CREATED, "{source}: {body}");
    }
    h.stop().await;
}

/// `orders` and their `lines` (`MASTER_DETAIL`).
async fn orders(h: &Harness) -> Tree {
    let t = h.tree().await;
    h.define("orders", None, json!([{"name": "name", "type": "STRING"}]), true)
        .await;
    h.define(
        "lines",
        None,
        json!([
            {"name": "name", "type": "STRING"},
            {"name": "order", "type": "MASTER_DETAIL", "reference": {"collection": "orders"}},
        ]),
        true,
    )
    .await;
    t
}

/// A line of order `order`, created by the root without an `orgNode`: its id.
async fn line(h: &Harness, order: &str) -> String {
    let doc = linked(json!({"name": "l"}), &[("order", "orders", Some(order))]);
    h.create_document("lines", doc).await["id"].as_str().unwrap().to_owned()
}

/// R29: a child is created at its master's node; naming another is refused.
#[sqlx::test(migrations = false)]
async fn child_takes_the_masters_node(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let t = orders(&h).await;
    let order = h.at("orders", t.a, json!({"name": "o"})).await;
    let child = line(&h, &order).await;
    assert_eq!(h.node_of("lines", &child).await, json!(t.a.to_string()));
    let b = t.b.to_string();
    let doc = linked(
        json!({"name": "l"}),
        &[
            ("order", "orders", Some(order.as_str())),
            ("orgNode", "org-nodes", Some(b.as_str())),
        ],
    );
    let (status, body) = h.call(Method::POST, "lines", Some(doc)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        Harness::errors_of(&body),
        [(
            "orgNodeFollowsMaster".to_owned(),
            "/data/relationships/orgNode".to_owned()
        )]
    );
    h.stop().await;
}

/// R29: a child does not move on its own.
#[sqlx::test(migrations = false)]
async fn child_cannot_move_alone(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let t = orders(&h).await;
    let order = h.at("orders", t.a, json!({"name": "o"})).await;
    let child = line(&h, &order).await;
    let b = t.b.to_string();
    let doc = linked(json!({}), &[("orgNode", "org-nodes", Some(b.as_str()))]);
    let (status, body) = h.call(Method::PATCH, &format!("lines/{child}"), Some(doc)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        Harness::errors_of(&body),
        [(
            "orgNodeFollowsMaster".to_owned(),
            "/data/relationships/orgNode".to_owned()
        )]
    );
    assert_eq!(h.node_of("lines", &child).await, json!(t.a.to_string()));
    h.stop().await;
}

/// R29: a master's move moves its children, and theirs, in the same write.
#[sqlx::test(migrations = false)]
async fn master_move_moves_children(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let t = orders(&h).await;
    h.define(
        "notes",
        None,
        json!([
            {"name": "name", "type": "STRING"},
            {"name": "line", "type": "MASTER_DETAIL", "reference": {"collection": "lines"}},
        ]),
        true,
    )
    .await;
    let order = h.at("orders", t.a, json!({"name": "o"})).await;
    let child = line(&h, &order).await;
    let doc = linked(json!({"name": "n"}), &[("line", "lines", Some(child.as_str()))]);
    let note = h.create_document("notes", doc).await["id"].as_str().unwrap().to_owned();
    let b = t.b.to_string();
    let doc = linked(json!({}), &[("orgNode", "org-nodes", Some(b.as_str()))]);
    let (status, body) = h.call(Method::PATCH, &format!("orders/{order}"), Some(doc)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(h.node_of("lines", &child).await, json!(b));
    assert_eq!(h.node_of("notes", &note).await, json!(b));
    h.stop().await;
}

/// R29 (reviewer S9): a master's move is bounded by `query.cascade.max-records`.
#[sqlx::test(migrations = false)]
async fn master_move_is_bounded(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::with(pool, connect, &[("query.cascade.max-records", "2")]).await;
    let t = orders(&h).await;
    let order = h.at("orders", t.a, json!({"name": "o"})).await;
    for _ in 0..3 {
        line(&h, &order).await;
    }
    let b = t.b.to_string();
    let doc = linked(json!({}), &[("orgNode", "org-nodes", Some(b.as_str()))]);
    let (status, body) = h.call(Method::PATCH, &format!("orders/{order}"), Some(doc)).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(code(&body), "CASCADE_TOO_LARGE");
    assert_eq!(h.node_of("orders", &order).await, json!(t.a.to_string()));
    h.stop().await;
}

/// R29 (reviewer S9): a `MASTER_DETAIL` needs a master with the same tree settings, and none in
/// a `root` collection.
#[sqlx::test(migrations = false)]
async fn master_detail_needs_equal_tree_settings(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let name = json!([{"name": "name", "type": "STRING"}]);
    h.define_with("ups", name, json!({"treeReads": "down-and-up"}))
        .await
        .unwrap();
    for target in ["ups", "users"] {
        let fields = json!([
            {"name": "name", "type": "STRING"},
            {"name": "master", "type": "MASTER_DETAIL", "reference": {"collection": target}},
        ]);
        let refused = h.define_with("kids", fields, json!({})).await.unwrap_err();
        let text = format!("{refused:?}");
        assert!(text.contains("treeScopeMismatch"), "{target}: {text}");
    }
    let fields = json!([
        {"name": "name", "type": "STRING"},
        {"name": "master", "type": "MASTER_DETAIL", "reference": {"collection": "ups"}},
    ]);
    h.define_with("kids", fields, json!({"treeReads": "down-and-up"}))
        .await
        .unwrap();
    h.stop().await;
}

/// R29 (reviewer N9): a child's errors come in order: a master the writer cannot read is
/// `reference`, before any `orgNodeFollowsMaster`.
#[sqlx::test(migrations = false)]
async fn child_errors_in_order(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let t = orders(&h).await;
    let on_b = h.at("orders", t.b, json!({"name": "o"})).await;
    h.bind(Some(t.a));
    let a1 = t.a1.to_string();
    let doc = linked(
        json!({"name": "l"}),
        &[
            ("order", "orders", Some(on_b.as_str())),
            ("orgNode", "org-nodes", Some(a1.as_str())),
        ],
    );
    let (status, body) = h.call(Method::POST, "lines", Some(doc)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        Harness::errors_of(&body),
        [("reference".to_owned(), "/data/relationships/order".to_owned())]
    );
    h.stop().await;
}

/// The `409 IN_USE` refusal of node `node`'s delete, committed in its own transaction.
async fn node_refusal(h: &Harness, node: Uuid) -> Value {
    let (status, body) = h.call(Method::DELETE, &format!("org-nodes/{node}"), None).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(code(&body), "IN_USE");
    body["errors"][0]["meta"].clone()
}

/// R30: a node that holds records is not deleted; the refusal names them as `{type, key, path}`,
/// and `dependantCount` counts the collections that hold any. Once they move, the delete goes.
#[sqlx::test(migrations = false)]
async fn guard_names_dependants(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let t = gadgets(&h).await;
    h.define("widgets", None, json!([{"name": "title", "type": "STRING"}]), true)
        .await;
    let x = h.node("X", "team", t.a).await;
    let gadget = h.at("gadgets", x, json!({"name": "g"})).await;
    let widget = h.at("widgets", x, json!({"title": "w"})).await;
    let meta = node_refusal(&h, x).await;
    assert_eq!(meta["dependantCount"], json!(2));
    let named: BTreeSet<(String, String, String)> = meta["dependants"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| {
            let text = |k: &str| d[k].as_str().unwrap().to_owned();
            (text("type"), text("key"), text("path"))
        })
        .collect();
    assert_eq!(
        named,
        BTreeSet::from([
            ("gadgets".to_owned(), gadget.clone(), "/orgNode".to_owned()),
            ("widgets".to_owned(), widget.clone(), "/orgNode".to_owned()),
        ])
    );
    let a = t.a.to_string();
    for (collection, id) in [("gadgets", &gadget), ("widgets", &widget)] {
        let doc = linked(json!({}), &[("orgNode", "org-nodes", Some(a.as_str()))]);
        let (status, body) = h.call(Method::PATCH, &format!("{collection}/{id}"), Some(doc)).await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }
    let (status, body) = h.call(Method::DELETE, &format!("org-nodes/{x}"), None).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    h.stop().await;
}

/// R30 (reviewer N4): one answer for a node with assignments and records, the assignments first.
#[sqlx::test(migrations = false)]
async fn guard_lists_assignments_first(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let t = gadgets(&h).await;
    let x = h.node("X", "team", t.a).await;
    let gadget = h.at("gadgets", x, json!({"name": "g"})).await;
    let assignment = Uuid::now_v7();
    let mut admin = h.tdb.admin().await;
    sqlx::query(
        "INSERT INTO org_assignment (id, tenant_id, user_id, org_node_id, profile_id) \
         SELECT $1, $2, $3, $4, id FROM profile WHERE tenant_id = $2 ORDER BY name LIMIT 1",
    )
    .bind(assignment)
    .bind(h.scope.id().as_uuid())
    .bind(h.admin)
    .bind(x)
    .execute(&mut admin)
    .await
    .unwrap();
    drop(admin);
    let meta = node_refusal(&h, x).await;
    assert_eq!(
        meta["dependants"],
        json!([
            {"type": "org-assignments", "key": assignment.to_string(), "path": "/orgNode"},
            {"type": "gadgets", "key": gadget, "path": "/orgNode"},
        ])
    );
    assert_eq!(meta["dependantCount"], json!(2));
    h.stop().await;
}

/// R28: a derive lookup copies a value only through a reference R28 admits, so no value reaches
/// a reader who cannot read its source: a writer at A copies from A1's gadget, and a reference to
/// B's gadget is refused before anything is derived.
#[sqlx::test(migrations = false)]
async fn derive_lookup_follows_the_rule(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let t = gadgets(&h).await;
    h.define(
        "labels",
        None,
        json!([
            {"name": "name", "type": "STRING"},
            {"name": "gadget", "type": "LOOKUP", "reference": {"collection": "gadgets"}},
            {"name": "copied", "type": "STRING", "derive": {
                "expression": "source", "lookups": {"source": {"reference": "gadget", "field": "name"}}}},
        ]),
        true,
    )
    .await;
    let on_a1 = h.at("gadgets", t.a1, json!({"name": "from-a1"})).await;
    let on_b = h.at("gadgets", t.b, json!({"name": "from-b"})).await;
    let a = t.a.to_string();
    // As the root (it reads B), placing the label at A: the rule, not the writer's reach, refuses.
    let doc = linked(
        json!({"name": "l"}),
        &[
            ("orgNode", "org-nodes", Some(a.as_str())),
            ("gadget", "gadgets", Some(on_b.as_str())),
        ],
    );
    let (status, body) = h.call(Method::POST, "labels", Some(doc)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        Harness::errors_of(&body),
        [(
            "referenceNotInReach".to_owned(),
            "/data/relationships/gadget".to_owned()
        )]
    );
    h.bind(Some(t.a));
    let doc = linked(json!({"name": "l"}), &[("gadget", "gadgets", Some(on_a1.as_str()))]);
    let made = h.create_document("labels", doc).await;
    assert_eq!(made["attributes"]["copied"], json!("from-a1"));
    h.stop().await;
}
