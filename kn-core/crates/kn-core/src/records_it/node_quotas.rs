//! Kn-dev spec p9/11, node quotas and usage over the record routes: stage 8c's refusals in both of
//! R7's forms, the counters the triggers keep (R2, R9, R11), the usage read (R23–R25) and R34's
//! member counts, tenant-wide whatever the caller's node. The tree is [`Tree`]'s: two regions
//! `A` and `B` under the root and a team `A1` under `A`; the caller is the tenant's admin.

use super::tree::Tree;
use super::*;

const QUOTAS: &str = "node-quotas";

/// `gadgets` (a `node` collection), the tree, and a `records` quota `name` on `gadgets` capping
/// `types` at `default`.
async fn capped(h: &Harness, name: &str, types: &[&str], default: Value) -> Tree {
    h.define("gadgets", Some("name"), gadget_fields(), true).await;
    let tree = h.tree().await;
    quota(h, name, types, default).await;
    tree
}

async fn quota(h: &Harness, name: &str, types: &[&str], default: Value) -> Uuid {
    h.root_create(
        QUOTAS,
        json!({
            "name": name, "label": format!("Gadgets {name}"), "meter": "records", "collection": "gadgets",
            "nodeTypes": types, "entitlement": format!("acc.{name}"), "default": default
        }),
    )
    .await
}

/// A gadget created at `node` by a request bound where [`Harness::bind`] says.
async fn place(h: &Harness, node: Uuid, name: &str) -> (StatusCode, Value) {
    let node = node.to_string();
    let body = linked(json!({"name": name}), &[("orgNode", "org-nodes", Some(node.as_str()))]);
    h.call(Method::POST, "gadgets", Some(body)).await
}

/// The first error's code and meta.
fn refusal(body: &Value) -> (String, Value) {
    let error = &body["errors"][0];
    (
        error["code"].as_str().unwrap_or_default().to_owned(),
        error["meta"].clone(),
    )
}

/// One meter of `node`'s usage as the bound caller reads it: `(used, direct, limit)`.
async fn meter(h: &Harness, node: Uuid, name: &str) -> (i64, i64, Value) {
    let (status, body) = h
        .call(Method::GET, &format!("org-node-usage?filter[orgNode][eq]={node}"), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let meters = body["data"][0]["attributes"]["meters"].as_array().unwrap();
    let entry = meters
        .iter()
        .find(|m| m["meter"] == name)
        .unwrap_or_else(|| panic!("{name} in {meters:?}"));
    (
        entry["used"].as_i64().unwrap(),
        entry["direct"].as_i64().unwrap(),
        entry["limit"].clone(),
    )
}

/// A user of the tenant, written as the platform, with `ACTIVE` assignments at `nodes` under the
/// admin's profile.
async fn person(h: &Harness, user_type: &str, nodes: &[Uuid]) -> Uuid {
    let id = Uuid::now_v7();
    let tenant = h.scope.id().as_uuid();
    let mut admin = h.tdb.admin().await;
    sqlx::query(
        "INSERT INTO platform_user (id, tenant_id, email, user_type, status, updated_at) \
         VALUES ($1, $2, $3, $4, 'ACTIVE', now())",
    )
    .bind(id)
    .bind(tenant)
    .bind(format!("{id}@seats.example.com"))
    .bind(user_type)
    .execute(&mut admin)
    .await
    .unwrap();
    for node in nodes {
        sqlx::query(
            "INSERT INTO org_assignment (id, tenant_id, user_id, org_node_id, profile_id) \
             SELECT $1, $2, $3, $4, profile_id FROM org_assignment \
             WHERE tenant_id = $2 AND user_id = $5 AND org_node_id = $2",
        )
        .bind(Uuid::now_v7())
        .bind(tenant)
        .bind(id)
        .bind(*node)
        .bind(h.admin)
        .execute(&mut admin)
        .await
        .unwrap();
    }
    id
}

/// R4, R5, R7: a records cap at a team refuses the create past it, in reach with the numbers;
/// an uncapped region takes any number.
#[sqlx::test(migrations = false)]
async fn records_cap_refuses_past_it(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let t = capped(&h, "teams", &["team"], json!(2)).await;
    for name in ["g1", "g2"] {
        let (status, body) = place(&h, t.a1, name).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    let (status, body) = place(&h, t.a1, "g3").await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    let (code, meta) = refusal(&body);
    assert_eq!(code, "QUOTA_EXCEEDED");
    assert_eq!(meta["kind"], "node");
    assert_eq!(meta["quota"], "teams");
    assert_eq!(meta["entitlement"], "acc.teams");
    assert_eq!(meta["orgNode"], t.a1.to_string());
    assert_eq!((meta["limit"].clone(), meta["used"].clone()), (json!(2), json!(2)));
    for name in ["b1", "b2", "b3"] {
        let (status, body) = place(&h, t.b, name).await;
        assert_eq!(status, StatusCode::CREATED, "a region is not capped: {body}");
    }
    h.stop().await;
}

/// R5, R7, R11: a region's cap covers its teams; a caller bound at the team is refused by the
/// region's cap with no node, limit or used.
#[sqlx::test(migrations = false)]
async fn ancestor_refusal_names_no_numbers(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let t = capped(&h, "regions", &["region"], json!(1)).await;
    h.bind(Some(t.a1));
    let (status, body) = place(&h, t.a1, "g1").await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, body) = place(&h, t.a1, "g2").await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    let (code, meta) = refusal(&body);
    assert_eq!(code, "QUOTA_EXCEEDED");
    assert_eq!(meta["kind"], "node");
    assert_eq!(meta["scope"], "ancestor");
    for hidden in ["orgNode", "limit", "used"] {
        assert!(meta.get(hidden).is_none(), "{hidden} in {meta}");
    }
    h.bind(None);
    h.stop().await;
}

/// R3: an override beats the default, and `null` lifts the cap.
#[sqlx::test(migrations = false)]
async fn override_beats_the_default(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let t = capped(&h, "teams", &["team"], json!(0)).await;
    let (status, body) = place(&h, t.a1, "g1").await;
    assert_eq!(status, StatusCode::CONFLICT, "the default is 0: {body}");
    let mut admin = h.tdb.admin().await;
    let set = "UPDATE org_node SET entitlement_overrides = $3 WHERE tenant_id = $1 AND id = $2";
    sqlx::query(set)
        .bind(h.scope.id().as_uuid())
        .bind(t.a1)
        .bind(json!({"acc.teams": 1}))
        .execute(&mut admin)
        .await
        .unwrap();
    let (status, body) = place(&h, t.a1, "g1").await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, _) = place(&h, t.a1, "g2").await;
    assert_eq!(status, StatusCode::CONFLICT);
    sqlx::query(set)
        .bind(h.scope.id().as_uuid())
        .bind(t.a1)
        .bind(json!({"acc.teams": null}))
        .execute(&mut admin)
        .await
        .unwrap();
    drop(admin);
    let (status, body) = place(&h, t.a1, "g2").await;
    assert_eq!(status, StatusCode::CREATED, "null lifts the cap: {body}");
    h.stop().await;
}

/// R2, R9, R11, R23: the trigger counts each node's own rows; usage rolls them up the tree, the
/// root's is live, and the capped node's quota meter carries its limit.
#[sqlx::test(migrations = false)]
async fn usage_rolls_up_the_tree(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let t = capped(&h, "teams", &["team"], json!(5)).await;
    for (node, name) in [(t.a1, "x1"), (t.a1, "x2"), (t.a, "y1"), (t.b, "z1"), (t.root, "r1")] {
        let (status, body) = place(&h, node, name).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    assert_eq!(meter(&h, t.a1, "quota:teams").await, (2, 2, json!(5)));
    assert_eq!(meter(&h, t.a, "quota:teams").await, (3, 1, Value::Null));
    assert_eq!(meter(&h, t.root, "quota:teams").await, (5, 1, Value::Null));
    assert_eq!(meter(&h, t.a, "nodes").await.0, 1);
    assert_eq!(meter(&h, t.root, "nodes").await, (3, 2, Value::Null));
    let mut admin = h.tdb.admin().await;
    let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM org_node_usage WHERE tenant_id = $1 AND org_node_id = $1")
        .bind(h.scope.id().as_uuid())
        .fetch_one(&mut admin)
        .await
        .unwrap();
    assert_eq!(rows, 0, "the root has no counter rows");
    drop(admin);
    h.stop().await;
}

/// R2, R34: seats count each `ACTIVE` assignment at its node, and a person at two nodes is two
/// seats in the subtree that holds both, yet one user tenant-wide (the root's live count);
/// portal seats are apart, and a suspended user counts nowhere.
#[sqlx::test(migrations = false)]
async fn seats_follow_assignments_and_status(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    h.define("gadgets", Some("name"), gadget_fields(), true).await;
    let t = h.tree().await;
    let before = meter(&h, t.root, "seats").await.0;
    let person_id = person(&h, "INTERNAL", &[t.a, t.a1]).await;
    person(&h, "PORTAL", &[t.a1]).await;
    assert_eq!(meter(&h, t.a1, "seats").await, (1, 1, Value::Null));
    assert_eq!(meter(&h, t.a, "seats").await, (2, 1, Value::Null));
    assert_eq!(meter(&h, t.a1, "portal-seats").await, (1, 1, Value::Null));
    assert_eq!(meter(&h, t.root, "seats").await.0, before + 1, "one user tenant-wide");
    let mut admin = h.tdb.admin().await;
    sqlx::query("UPDATE platform_user SET status = 'INACTIVE' WHERE tenant_id = $1 AND id = $2")
        .bind(h.scope.id().as_uuid())
        .bind(person_id)
        .execute(&mut admin)
        .await
        .unwrap();
    drop(admin);
    assert_eq!(meter(&h, t.a, "seats").await, (0, 0, Value::Null));
    h.stop().await;
}

/// R24, R25: one filter is required; a node out of reach is `404` and its children an empty
/// page; without `VIEW_NODE_USAGE` the read is `403`.
#[sqlx::test(migrations = false)]
async fn usage_reads_only_in_reach(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    h.define("gadgets", Some("name"), gadget_fields(), true).await;
    let t = h.tree().await;
    let (status, body) = h.call(Method::GET, "org-node-usage", None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["errors"][0]["code"], "INVALID_QUERY");
    let (status, body) = h
        .call(
            Method::GET,
            &format!("org-node-usage?filter[parent][eq]={}", t.root),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let ids: Vec<&str> = body["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, [t.a.to_string(), t.b.to_string()], "children by name");
    h.bind(Some(t.a));
    let (status, body) = h
        .call(
            Method::GET,
            &format!("org-node-usage?filter[orgNode][eq]={}", t.b),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    let (status, body) = h
        .call(Method::GET, &format!("org-node-usage?filter[parent][eq]={}", t.b), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"], json!([]));
    meter(&h, t.a1, "seats").await;
    h.rules.lock().unwrap().permissions.insert("VIEW_NODE_USAGE".to_owned());
    let (status, body) = h
        .call(
            Method::GET,
            &format!("org-node-usage?filter[orgNode][eq]={}", t.a),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    h.bind(None);
    h.stop().await;
}

/// R34 (Craig, 2026-12-13): a member quota counts its owner's rows once, tenant-wide, whatever
/// node they sit at and whatever node the caller is bound to: a caller below the root is refused
/// by rows it cannot read, and its view never changes the count.
#[sqlx::test(migrations = false)]
async fn member_quota_counts_tenant_wide(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    h.define("gadgets", Some("name"), gadget_fields(), true).await;
    let t = h.tree().await;
    h.retree("gadgets", json!({"ownerField": "createdBy"})).await.unwrap();
    h.root_create(
        "member-quotas",
        json!({"name": "gadgets", "label": "Gadgets", "collection": "gadgets", "entitlement": "acc.gadgets",
            "appliesTo": ["INTERNAL"], "default": 2}),
    )
    .await;
    for (node, name) in [(t.a1, "g1"), (t.b, "g2")] {
        let (status, body) = place(&h, node, name).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    h.bind(Some(t.a1));
    let (status, body) = place(&h, t.a1, "g3").await;
    assert_eq!(status, StatusCode::CONFLICT, "B's row counts at A1: {body}");
    let (code, meta) = refusal(&body);
    assert_eq!(
        (code.as_str(), meta["kind"].as_str()),
        ("QUOTA_EXCEEDED", Some("member"))
    );
    assert_eq!(meta["used"], 2);
    h.bind(None);
    let mut admin = h.tdb.admin().await;
    let used: i64 = sqlx::query_scalar("SELECT sum(used)::bigint FROM member_quota_usage WHERE tenant_id = $1")
        .bind(h.scope.id().as_uuid())
        .fetch_one(&mut admin)
        .await
        .unwrap();
    assert_eq!(used, 2, "one counter row per owner, tenant-wide");
    drop(admin);
    h.stop().await;
}

/// R33: a collection a node quota counts keeps `treeScope: node`.
#[sqlx::test(migrations = false)]
async fn capped_collection_keeps_tree_scope(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    capped(&h, "teams", &["team"], json!(2)).await;
    match h.retree("gadgets", json!({"treeScope": "tenant"})).await {
        Err(core_metadata::WriteError::Conflict { code, meta, .. }) => {
            assert_eq!(code, "IN_USE");
            assert_eq!(meta["dependants"][0]["type"], QUOTAS);
        }
        other => panic!("not IN_USE: {other:?}"),
    }
    h.stop().await;
}

/// R32: a writer below the root may not retype a node out of a capped type; the root may.
/// Stage 8c through the pipeline, as the record routes keep a node write to the node admin's
/// routes (p9/07).
#[sqlx::test(migrations = false)]
async fn non_root_retype_out_of_a_cap_is_refused(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let t = capped(&h, "teams", &["team"], json!(2)).await;
    let body = json!({"name": "squad", "displayName": "squad", "allowedParents": ["region"]});
    h.root_create(core_org_tree::TYPES, body).await;
    // The admin, assigned at A with its root profile: a node admin there (p9/07).
    let mut admin = h.tdb.admin().await;
    sqlx::query(
        "INSERT INTO org_assignment (id, tenant_id, user_id, org_node_id, profile_id) \
         SELECT $1, $2, $3, $4, profile_id FROM org_assignment \
         WHERE tenant_id = $2 AND user_id = $3 AND org_node_id = $2",
    )
    .bind(Uuid::now_v7())
    .bind(h.scope.id().as_uuid())
    .bind(h.admin)
    .bind(t.a)
    .execute(&mut admin)
    .await
    .unwrap();
    drop(admin);
    let actor = h.actor();
    let request = Request::testing(&actor, None, None);
    let nodes = h.pipeline.registry().get(core_org_tree::NODES).unwrap();
    let binding = kn_db::NodeBinding::node_of_user(t.a, h.admin);
    let mut tx = h.db.begin_tenant(&h.scope, binding).await.unwrap();
    let refused = h
        .pipeline
        .update(
            &mut Tx::Tenant(&mut tx),
            &request,
            nodes,
            t.a1,
            record(json!({"nodeType": "squad"})),
        )
        .await
        .unwrap_err();
    tx.rollback().await.unwrap();
    match refused {
        core_metadata::WriteError::Refused { code, .. } => assert_eq!(code, "NODE_QUOTA_RETYPE"),
        other => panic!("not NODE_QUOTA_RETYPE: {other:?}"),
    }
    let mut tx =
        h.db.begin_tenant(&h.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let written = h
        .pipeline
        .update(
            &mut Tx::Tenant(&mut tx),
            &request,
            nodes,
            t.a1,
            record(json!({"nodeType": "squad"})),
        )
        .await
        .expect("the root may retype out");
    h.commit(tx, written.pending, false).await;
    h.stop().await;
}
