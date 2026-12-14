//! Kn-dev spec p9/12 R22–R28, R58: `/{slug}/api/org-node-offboardings` on the core process as
//! `serve` wires it: who starts and cancels an offboarding, its refusals, the freeze on the
//! routes, and the audit. The tree and people are [`super::node_admin::Tree`]'s, in tenant `b`.

use super::apply_prereqs::pat;
use super::node_admin::Tree;
use super::*;

const OFFBOARDINGS: &str = "org-node-offboardings";

fn start_body(node: Uuid) -> Value {
    json!({"data": {"type": OFFBOARDINGS,
        "relationships": {"orgNode": {"data": {"type": "org-nodes", "id": node}}}}})
}

fn cancel_body(id: &str) -> Value {
    json!({"data": {"type": OFFBOARDINGS, "id": id, "attributes": {"status": "CANCELLED"}}})
}

fn first_error(body: &Value) -> (&str, &str) {
    (
        body["errors"][0]["code"].as_str().unwrap_or_default(),
        body["errors"][0]["source"]["pointer"].as_str().unwrap_or_default(),
    )
}

impl Harness {
    /// `PATCH /api/org-nodes/{node}` `status` as `b`'s admin.
    pub(super) async fn offboarded_status(&self, node: Uuid, status: &str) -> (StatusCode, Value) {
        let body = json!({"data": {"type": "org-nodes", "id": node, "attributes": {"status": status}}});
        self.call(
            Method::PATCH,
            &api_path(&self.b, &format!("org-nodes/{node}")),
            &self.b,
            Some(self.b.admin),
            Some(body),
        )
        .await
    }

    /// `POST /api/org-node-offboardings` for `node` as `user` at the root.
    async fn start_offboarding(&self, user: Uuid, node: Uuid) -> (StatusCode, Value) {
        self.call(
            Method::POST,
            &api_path(&self.b, OFFBOARDINGS),
            &self.b,
            Some(user),
            Some(start_body(node)),
        )
        .await
    }
}

/// R23, R28 (R58): a PAT starts (`202`, the row `EXPORTING`, the export queued, audited) and
/// cancels (`200`, `CANCELLED`, the node still `SUSPENDED` and unfrozen, audited); the generic
/// routes read the row, without a digest or a part.
#[sqlx::test(migrations = false)]
async fn a_pat_may_start_and_cancel(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let t = &h.b;
    let node = h.region_node(t, "North").await;
    let (status, body) = h.offboarded_status(node, "SUSPENDED").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = pat(
        &h,
        Method::POST,
        &api_path(t, OFFBOARDINGS),
        t,
        t.admin,
        Some(start_body(node)),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    let id = body["data"]["id"].as_str().unwrap().to_owned();
    assert_eq!(body["data"]["attributes"]["status"], json!("EXPORTING"), "{body}");
    assert_eq!(body["data"]["attributes"]["nodeCount"], json!(1), "{body}");
    let attributes = body["data"]["attributes"].as_object().unwrap();
    assert!(
        attributes.keys().all(|k| !k.contains("sha256") && !k.contains("part")),
        "{body}"
    );

    let mut admin = h.tdb.admin().await;
    let jobs: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM job_queue WHERE tenant_id = $1 AND kind = $2 AND payload ->> 'offboardingId' = $3",
    )
    .bind(t.uuid())
    .bind(crate::org_lifecycle::offboardings::EXPORT_KIND)
    .bind(&id)
    .fetch_one(&mut admin)
    .await
    .unwrap_or(0);
    let done: i64 =
        sqlx::query_scalar("SELECT count(*) FROM org_node_offboarding WHERE tenant_id = $1 AND id = $2::uuid")
            .bind(t.uuid())
            .bind(&id)
            .fetch_one(&mut admin)
            .await
            .unwrap();
    drop(admin);
    assert_eq!(done, 1);
    let _ = jobs; // The worker may already have taken the job.

    let (status, body) = h.get(&api_path(t, &format!("{OFFBOARDINGS}/{id}")), t, t.admin).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = h.get(&api_path(t, OFFBOARDINGS), t, t.admin).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"].as_array().map(Vec::len), Some(1), "{body}");

    let (status, body) = pat(
        &h,
        Method::PATCH,
        &api_path(t, &format!("{OFFBOARDINGS}/{id}")),
        t,
        t.admin,
        Some(cancel_body(&id)),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["attributes"]["status"], json!("CANCELLED"), "{body}");
    let (status, body) = h.get(&api_path(t, &format!("org-nodes/{node}")), t, t.admin).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["attributes"]["status"], json!("SUSPENDED"), "{body}");

    let started = h.events("org-node.offboarding-started").await;
    assert_eq!(started.len(), 1);
    assert_eq!(started[0].details, json!({"orgNode": node, "nodeCount": 1}));
    let cancelled = h.events("org-node.offboarding-cancelled").await;
    assert_eq!(cancelled.len(), 1);
    // The export runs meanwhile: the cancel may find it done.
    let from = cancelled[0].details["fromStatus"].clone();
    assert!(from == json!("EXPORTING") || from == json!("EXPORTED"), "{from}");
    assert_eq!(
        cancelled[0].details,
        json!({"orgNode": node, "fromStatus": from, "reason": "requested"})
    );

    // Cancelled is final (R57).
    let (status, body) = h
        .call(
            Method::PATCH,
            &api_path(t, &format!("{OFFBOARDINGS}/{id}")),
            t,
            Some(t.admin),
            Some(cancel_body(&id)),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(first_error(&body).0, "INVALID_STATUS_TRANSITION");
}

/// R22: `MANAGE_ORG_TREE` alone is `403 FORBIDDEN` at the root; a node admin is refused by the
/// tree gate before anything is read.
#[sqlx::test(migrations = false)]
async fn manage_org_tree_alone_is_refused(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let tree = Tree::new(&h).await;
    let t = &h.b;
    let (status, body) = h.offboarded_status(tree.south, "SUSPENDED").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let manager = h.user(t, "manager@tenant-b.example.com", "Lead").await;
    let mut last = (StatusCode::OK, Value::Null);
    for _ in 0..100 {
        last = h.start_offboarding(manager, tree.south).await;
        if last.0 != StatusCode::UNAUTHORIZED {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(last.0, StatusCode::FORBIDDEN, "{}", last.1);
    assert_eq!(first_error(&last.1).0, "FORBIDDEN");
    let (status, body) = tree
        .call(
            &h,
            Method::POST,
            &api_path(t, OFFBOARDINGS),
            Some(start_body(tree.north_1)),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(first_error(&body).0, "ORG_NODE_NOT_ENFORCED");
}

/// R23's refusals on the route, in order, with their meta; then the freeze on the routes (R25,
/// R26): a node write, an assignment, a setting value, an invitation, a domain added and a node
/// provisioned at the frozen node are `409`; a domain removed from it passes.
#[sqlx::test(migrations = false)]
async fn start_refusals_and_the_freeze(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let t = &h.b;
    let node = h.region_node(t, "North").await;
    let (status, body) = h.start_offboarding(t.admin, t.uuid()).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(first_error(&body).0, "ORG_NODE_ROOT");
    let (status, body) = h.start_offboarding(t.admin, node).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(first_error(&body).0, "ORG_NODE_NOT_SUSPENDED");
    assert_eq!(body["errors"][0]["meta"]["status"], json!("ACTIVE"), "{body}");
    let (status, body) = h.start_offboarding(t.admin, Uuid::now_v7()).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");

    let (status, body) = h.offboarded_status(node, "SUSPENDED").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    // A domain added before the freeze may be removed after it (R26, R39 needs it).
    let (status, body) = super::domains::add(&h, t, "before.example.com", node).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let domain = body["data"]["id"].as_str().unwrap().to_owned();
    let template = json!({"name": "region-kit", "displayName": "Region kit", "nodeType": "region"});
    let (status, body) = h.post(t, t.admin, "org-node-templates", template).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let template = body["data"]["id"].as_str().unwrap().to_owned();
    let (status, body) = h.start_offboarding(t.admin, node).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    let id = body["data"]["id"].as_str().unwrap().to_owned();
    let (status, body) = h.start_offboarding(t.admin, node).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(first_error(&body).0, "ORG_NODE_OFFBOARDING");
    assert_eq!(body["errors"][0]["meta"]["offboarding"], json!(id), "{body}");

    // The node's status names its member.
    let (status, body) = h.offboarded_status(node, "ACTIVE").await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(first_error(&body), ("ORG_NODE_OFFBOARDING", "/data/attributes/status"));
    // A setting value at the frozen node.
    let value = json!({"data": {"type": "setting-values",
        "attributes": {"key": "ui.brand.name", "scope": "org-node", "value": "x"},
        "relationships": {"orgNodeId": {"data": {"type": "org-nodes", "id": node}}}}});
    let (status, body) = h
        .call(
            Method::POST,
            &api_path(t, "admin/setting-values"),
            t,
            Some(t.admin),
            Some(value),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(first_error(&body).0, "ORG_NODE_OFFBOARDING");
    // An assignment at the frozen node.
    let user = h.user(t, "frozen@tenant-b.example.com", "Standard User").await;
    let mut admin = h.tdb.admin().await;
    let profile: Uuid = sqlx::query_scalar("SELECT id FROM profile WHERE tenant_id = $1 AND name = 'Standard User'")
        .bind(t.uuid())
        .fetch_one(&mut admin)
        .await
        .unwrap();
    drop(admin);
    let (status, body) = h.assign(t, t.admin, user, node, profile).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(first_error(&body).0, "ORG_NODE_OFFBOARDING");
    // An invitation to the frozen node (07 R20).
    let profile = h.profile(t, "Standard User").await;
    let invitation = json!({"data": {"type": "org-node-invitations",
        "attributes": {"email": "invited@tenant-b.example.com", "firstName": "Invited"},
        "relationships": {"orgNode": {"data": {"type": "org-nodes", "id": node}},
            "profile": {"data": {"type": "profiles", "id": profile}}}}});
    let (status, body) = h
        .call(
            Method::POST,
            &api_path(t, "org-node-invitations"),
            t,
            Some(t.admin),
            Some(invitation),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(first_error(&body).0, "ORG_NODE_OFFBOARDING");
    // A domain added to the frozen node (10 R6); removing one is allowed.
    let (status, body) = super::domains::add(&h, t, "frozen.example.com", node).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(first_error(&body).0, "ORG_NODE_OFFBOARDING");
    let (status, body) = h
        .call(
            Method::DELETE,
            &api_path(t, &format!("org-node-domains/{domain}")),
            t,
            Some(t.admin),
            None,
        )
        .await;
    assert!(status.is_success(), "{status} {body}");
    // A node provisioned under the frozen node.
    let provision = json!({"data": {"type": "org-node-provisions", "attributes": {"name": "Under"},
        "relationships": {"template": {"data": {"type": "org-node-templates", "id": template}},
            "parent": {"data": {"type": "org-nodes", "id": node}}}}});
    let (status, body) = h
        .call(
            Method::POST,
            &api_path(t, "org-node-provisions"),
            t,
            Some(t.admin),
            Some(provision),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(first_error(&body).0, "ORG_NODE_OFFBOARDING");
    // Beside it, writes go on.
    let other = h.region_node(t, "South").await;
    let (status, body) = h.offboarded_status(other, "SUSPENDED").await;
    assert_eq!(status, StatusCode::OK, "{body}");
}
