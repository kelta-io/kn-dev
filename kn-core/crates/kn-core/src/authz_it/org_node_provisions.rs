//! Kn-dev spec p9/12 R7–R15: `POST /{slug}/api/org-node-provisions` on the core process as
//! `serve` wires it. The tree and people are [`super::node_admin::Tree`]'s, in tenant `b`.

use super::node_admin::Tree;
use super::*;

const PROVISIONS: &str = "org-node-provisions";

fn link(kind: &str, id: Uuid) -> Value {
    json!({"data": {"type": kind, "id": id}})
}

fn provision(template: Uuid, parent: Uuid, attributes: Value) -> Value {
    json!({"data": {"type": PROVISIONS, "attributes": attributes,
        "relationships": {"template": link("org-node-templates", template), "parent": link("org-nodes", parent)}}})
}

fn pointer(body: &Value) -> &str {
    body["errors"][0]["source"]["pointer"].as_str().unwrap_or_default()
}

impl Harness {
    /// An `org-node-templates` row of `b` written by its admin: its id.
    async fn template_of(&self, attributes: Value) -> Uuid {
        let (status, body) = self.post(&self.b, self.b.admin, "org-node-templates", attributes).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        crate::testing::parse_any(body["data"]["id"].as_str().unwrap()).unwrap()
    }

    /// `b`'s node-scoped collection `tasks`, whose `title` is required.
    async fn tasks(&self) {
        let items = json!({"items": [
            {"configType": "collections", "content": {"name": "tasks", "displayName": "Tasks"}},
            {"configType": "fields", "content": {"collectionId": "tasks", "name": "title",
                "fieldType": "STRING", "required": true}},
        ]});
        self.items_applied(&self.b, items).await;
    }

    /// A provision as `b`'s admin, at the root.
    async fn provision_as_admin(&self, body: Value) -> (StatusCode, Value) {
        self.call(
            Method::POST,
            &api_path(&self.b, PROVISIONS),
            &self.b,
            Some(self.b.admin),
            Some(body),
        )
        .await
    }

    async fn scalar(&self, sql: &'static str, a: Uuid, b: &str) -> i64 {
        let mut admin = self.tdb.admin().await;
        sqlx::query_scalar(sql)
            .bind(a)
            .bind(b)
            .fetch_one(&mut admin)
            .await
            .unwrap()
    }
}

/// R10, R8: a node admin without `CUSTOMIZE_APPLICATION` provisions below its node from a
/// template that holds `ui.brand.name`: the value is written at the new node with the template's
/// authority, though the node admin's own write of it is refused.
#[sqlx::test(migrations = false)]
async fn node_admin_writes_a_value_it_cannot_write_itself(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let tree = Tree::new(&h).await;
    let template = h
        .template_of(
            json!({"name": "branch-kit", "displayName": "Branch kit", "nodeType": "branch",
            "settings": {"ui.brand.name": "Branch"}}),
        )
        .await;
    let (status, body) = tree
        .call(
            &h,
            Method::POST,
            &api_path(&h.b, PROVISIONS),
            Some(provision(template, tree.north, json!({"name": "North-2"}))),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(
        body["data"]["attributes"],
        json!({"seedCount": 0, "settingCount": 1}),
        "{body}"
    );
    let node = crate::testing::parse_any(body["data"]["id"].as_str().unwrap()).unwrap();
    assert_eq!(
        body["data"]["relationships"]["orgNode"]["data"]["id"],
        json!(node.to_string())
    );
    assert_eq!(
        body["data"]["relationships"]["invitation"]["data"],
        Value::Null,
        "{body}"
    );

    let path = admin_path(&h.b, &format!("setting-values?filter[orgNodeId]={node}"));
    let (status, values) = h.get(&path, &h.b, h.b.admin).await;
    assert_eq!(status, StatusCode::OK, "{values}");
    let values = values["data"].as_array().cloned().unwrap_or_default();
    assert_eq!(values.len(), 1, "{values:?}");
    assert_eq!(values[0]["attributes"]["key"], "ui.brand.name");
    assert_eq!(values[0]["attributes"]["value"], "Branch");

    // Its own write of the same value is refused.
    let own = json!({"data": {"type": "setting-values",
        "attributes": {"scope": "org-node", "key": "ui.brand.name", "value": "Mine"},
        "relationships": {"orgNodeId": link("org-nodes", node)}}});
    let (status, body) = tree
        .call(&h, Method::POST, &admin_path(&h.b, "setting-values"), Some(own))
        .await;
    assert!(status.is_client_error(), "{status} {body}");
    assert_ne!(status, StatusCode::CREATED, "{body}");

    // A parent out of reach keeps the node create's pointer (R8).
    let (status, body) = tree
        .call(
            &h,
            Method::POST,
            &api_path(&h.b, PROVISIONS),
            Some(provision(template, tree.south, json!({"name": "South-2"}))),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(pointer(&body), "/data/relationships/parent", "{body}");
}

/// R14: `201` with no `Location`: there is no read route.
#[sqlx::test(migrations = false)]
async fn no_location_header(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let north = h.region_node(&h.b, "North").await;
    let _ = north;
    let template = h
        .template_of(json!({"name": "region-kit", "displayName": "Region kit", "nodeType": "region"}))
        .await;
    let response = h
        .send(
            Method::POST,
            &api_path(&h.b, PROVISIONS),
            &h.b,
            Some(h.b.admin),
            Some(provision(template, h.b.uuid(), json!({"name": "West"}))),
        )
        .await;
    assert_eq!(response.status(), StatusCode::CREATED);
    assert!(response.headers().get("location").is_none());
}

/// R12: `admin` needs the caller's `MANAGE_USERS` (`403 FORBIDDEN` at `/data/attributes/admin`)
/// and the template's `adminProfile` (`400 adminProfileMissing`); with both, the first admin is
/// invited at the new node with that profile. A refusal creates nothing.
#[sqlx::test(migrations = false)]
async fn admin_needs_manage_users(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    h.region_node(&h.b, "North").await;
    let keeper = h
        .on_profile(&h.b, "Tree Keeper", &["API_ACCESS", "MANAGE_ORG_TREE"])
        .await;
    let invites = h
        .template_of(
            json!({"name": "invites", "displayName": "Invites", "nodeType": "region",
            "adminProfile": "Standard User"}),
        )
        .await;
    let bare = h
        .template_of(json!({"name": "bare", "displayName": "Bare", "nodeType": "region"}))
        .await;
    let admin = json!({"email": "first@tenant-b.example.com", "firstName": "First"});

    let body = provision(invites, h.b.uuid(), json!({"name": "Kept", "admin": admin}));
    let (status, refused) = h
        .call(
            Method::POST,
            &api_path(&h.b, PROVISIONS),
            &h.b,
            Some(keeper),
            Some(body),
        )
        .await;
    assert_eq!(
        (status, code(&refused)),
        (StatusCode::FORBIDDEN, "FORBIDDEN"),
        "{refused}"
    );
    assert_eq!(pointer(&refused), "/data/attributes/admin", "{refused}");

    let body = provision(bare, h.b.uuid(), json!({"name": "Bare", "admin": admin}));
    let (status, refused) = h.provision_as_admin(body).await;
    assert_eq!(
        (status, code(&refused)),
        (StatusCode::BAD_REQUEST, "adminProfileMissing"),
        "{refused}"
    );
    assert_eq!(pointer(&refused), "/data/attributes/admin", "{refused}");
    let named = "SELECT count(*) FROM org_node WHERE tenant_id = $1 AND name = $2";
    assert_eq!(h.scalar(named, h.b.uuid(), "Kept").await, 0);
    assert_eq!(h.scalar(named, h.b.uuid(), "Bare").await, 0);

    let body = provision(invites, h.b.uuid(), json!({"name": "Invited", "admin": admin}));
    let (status, answer) = h.provision_as_admin(body).await;
    assert_eq!(status, StatusCode::CREATED, "{answer}");
    let node = crate::testing::parse_any(answer["data"]["id"].as_str().unwrap()).unwrap();
    assert!(
        answer["data"]["relationships"]["invitation"]["data"]["id"].is_string(),
        "{answer}"
    );
    let standard = h.profile(&h.b, "Standard User").await;
    let mut db = h.tdb.admin().await;
    let held: Vec<(Uuid, Uuid)> = sqlx::query_as(
        "SELECT a.org_node_id, a.profile_id FROM org_assignment a JOIN platform_user u ON u.id = a.user_id \
         WHERE u.tenant_id = $1 AND u.email = $2",
    )
    .bind(h.b.uuid())
    .bind("first@tenant-b.example.com")
    .fetch_all(&mut db)
    .await
    .unwrap();
    assert_eq!(held, [(node, standard)]);
}

/// R13, R11: a seed the pipeline refuses fails the provision with its status and code and
/// `meta.template` `{member: "/seed/<i>"}`; no node, value, seed, user, invitation or audit event
/// is left.
#[sqlx::test(migrations = false)]
async fn failure_enqueues_nothing(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    h.region_node(&h.b, "North").await;
    h.tasks().await;
    let template = h
        .template_of(json!({"name": "broken", "displayName": "Broken", "nodeType": "region",
        "settings": {"ui.brand.name": "Broken"}, "adminProfile": "Standard User",
        "seed": [
            {"collection": "tasks", "key": "first", "attributes": {"title": "First"}},
            {"collection": "tasks", "key": "second", "attributes": {}},
        ]}))
        .await;
    let created_before = h.events("org-node.created").await.len();
    let body = provision(
        template,
        h.b.uuid(),
        json!({"name": "Broken", "admin": {"email": "broken@tenant-b.example.com"}}),
    );
    let (status, refused) = h.provision_as_admin(body).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
    assert_eq!(
        refused["errors"][0]["meta"]["template"],
        json!({"member": "/seed/1"}),
        "{refused}"
    );

    let tenant = h.b.uuid();
    assert_eq!(
        h.scalar(
            "SELECT count(*) FROM org_node WHERE tenant_id = $1 AND name = $2",
            tenant,
            "Broken"
        )
        .await,
        0
    );
    assert_eq!(
        h.scalar(
            "SELECT count(*) FROM setting_value WHERE tenant_id = $1 AND key = $2",
            tenant,
            "ui.brand.name"
        )
        .await,
        0
    );
    assert_eq!(
        h.scalar(
            "SELECT count(*) FROM platform_user WHERE tenant_id = $1 AND email = $2",
            tenant,
            "broken@tenant-b.example.com"
        )
        .await,
        0
    );
    assert_eq!(
        h.scalar(
            "SELECT count(*) FROM org_node_invitation WHERE tenant_id = $1 AND user_type <> $2",
            tenant,
            ""
        )
        .await,
        0
    );
    let mut db = h.tdb.admin().await;
    let schema: String = sqlx::query_scalar("SELECT data_schema FROM tenant WHERE id = $1")
        .bind(tenant)
        .fetch_one(&mut db)
        .await
        .unwrap();
    let seeded: i64 = sqlx::QueryBuilder::<sqlx::Postgres>::new(format!("SELECT count(*) FROM \"{schema}\".tasks"))
        .build_query_scalar()
        .fetch_one(&mut db)
        .await
        .unwrap();
    assert_eq!(seeded, 0);
    assert!(h.events("org-node.provisioned").await.is_empty());
    assert!(h.events(org_invitation_sent()).await.is_empty());
    assert_eq!(h.events("org-node.created").await.len(), created_before);
}

fn org_invitation_sent() -> &'static str {
    core_authz::org_invitations::SENT
}

/// R15: the tree lock the node create took is held while the seeds are written: a node write
/// during a provision whose seed waits answers `503 DATABASE_BUSY` past
/// `org-tree.lock-timeout-ms`, and the provision then commits.
#[sqlx::test(migrations = false)]
async fn holds_the_tree_lock_for_its_seeds(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::with_settings(pool, connect, &[("org-tree.lock-timeout-ms", "300")]).await;
    let north = h.region_node(&h.b, "North").await;
    h.tasks().await;
    let template = h
        .template_of(json!({"name": "seeded", "displayName": "Seeded", "nodeType": "region",
            "seed": [{"collection": "tasks", "key": "first", "attributes": {"title": "First"}}]}))
        .await;
    let mut holder = h.tdb.admin().await;
    let schema: String = sqlx::query_scalar("SELECT data_schema FROM tenant WHERE id = $1")
        .bind(h.b.uuid())
        .fetch_one(&mut holder)
        .await
        .unwrap();
    sqlx::query("BEGIN").execute(&mut holder).await.unwrap();
    sqlx::QueryBuilder::<sqlx::Postgres>::new(format!("LOCK TABLE \"{schema}\".tasks IN ACCESS EXCLUSIVE MODE"))
        .build()
        .execute(&mut holder)
        .await
        .unwrap();
    let provisioning = h.provision_as_admin(provision(template, h.b.uuid(), json!({"name": "Seeded"})));
    let other = async {
        tokio::time::sleep(Duration::from_millis(1500)).await;
        let rename = json!({"data": {"type": "org-nodes", "id": north, "attributes": {"name": "North renamed"}}});
        let answer = h
            .call(
                Method::PATCH,
                &api_path(&h.b, &format!("org-nodes/{north}")),
                &h.b,
                Some(h.b.admin),
                Some(rename),
            )
            .await;
        sqlx::query("ROLLBACK").execute(&mut holder).await.unwrap();
        answer
    };
    let ((status, provisioned), (renamed, refused)) = tokio::join!(provisioning, other);
    assert_eq!(
        (renamed, code(&refused)),
        (StatusCode::SERVICE_UNAVAILABLE, "DATABASE_BUSY"),
        "{refused}"
    );
    assert_eq!(status, StatusCode::CREATED, "{provisioned}");
    assert_eq!(
        provisioned["data"]["attributes"]["seedCount"],
        json!(1),
        "{provisioned}"
    );
}

/// R15: `org-node.provisioned` names the template, the parent, the counts and whether an admin
/// was invited, beside 01's `org-node.created`; each seed's id is derived from the node (R11).
#[sqlx::test(migrations = false)]
async fn audits_provisioned(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    h.region_node(&h.b, "North").await;
    h.tasks().await;
    let template = h
        .template_of(
            json!({"name": "audited", "displayName": "Audited", "nodeType": "region",
            "settings": {"ui.brand.name": "Audited"}, "adminProfile": "Standard User",
            "seed": [
                {"collection": "tasks", "key": "first", "attributes": {"title": "First"}},
                {"collection": "tasks", "key": "second", "attributes": {"title": "Second"}},
            ]}),
        )
        .await;
    let body = provision(
        template,
        h.b.uuid(),
        json!({"name": "Audited", "admin": {"email": "audited@tenant-b.example.com"}}),
    );
    let (status, answer) = h.provision_as_admin(body).await;
    assert_eq!(status, StatusCode::CREATED, "{answer}");
    let node_id = answer["data"]["id"].as_str().unwrap();
    let node = crate::testing::parse_any(node_id).unwrap();
    assert_eq!(answer["data"]["attributes"], json!({"seedCount": 2, "settingCount": 1}));
    let events = h.events("org-node.provisioned").await;
    assert_eq!(events.len(), 1);
    assert_eq!(
        events[0].details,
        json!({"template": "audited", "parent": h.b.uuid(), "seedCount": 2, "settingCount": 1, "invited": true})
    );
    let first = core_org_tree::templates::seed_id(node, "tasks", "first");
    let prefixes = core_model::Prefixes::of([("tasks", crate::testing::test_prefix("tasks").as_str())]);
    let first = prefixes.wire("tasks", &first.to_string());
    let (status, seed) = h.get(&api_path(&h.b, &format!("tasks/{first}")), &h.b, h.b.admin).await;
    assert_eq!(status, StatusCode::OK, "{seed}");
    assert_eq!(
        seed["data"]["relationships"]["orgNode"]["data"]["id"],
        json!(node_id),
        "{seed}"
    );
}

/// R4, D16: a seed's reference is `references` (JSON:API reserves `relationships` inside an
/// attribute value), so a template with one is saved and served through the record routes, and
/// its provision writes the reference to the derived id of the seed it names.
#[sqlx::test(migrations = false)]
async fn a_seed_reference_is_served_and_provisioned(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    h.region_node(&h.b, "North").await;
    h.tasks().await;
    let items = json!({"items": [
        {"configType": "fields", "content": {"collectionId": "tasks", "name": "follows",
            "fieldType": "LOOKUP", "referenceCollectionId": "tasks"}},
    ]});
    h.items_applied(&h.b, items).await;
    let (status, saved) = h
        .post(
            &h.b,
            h.b.admin,
            "org-node-templates",
            json!({"name": "linked", "displayName": "Linked", "nodeType": "region",
            "seed": [
                {"collection": "tasks", "key": "second", "attributes": {"title": "Second"},
                    "references": {"follows": {"collection": "tasks", "key": "first"}}},
                {"collection": "tasks", "key": "first", "attributes": {"title": "First"}},
            ]}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{saved}");
    assert_eq!(
        saved["data"]["attributes"]["seed"][0]["references"],
        json!({"follows": {"collection": "tasks", "key": "first"}}),
        "{saved}"
    );
    let template = crate::testing::parse_any(saved["data"]["id"].as_str().unwrap()).unwrap();
    let (status, answer) = h
        .provision_as_admin(provision(template, h.b.uuid(), json!({"name": "Linked"})))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{answer}");
    let node = crate::testing::parse_any(answer["data"]["id"].as_str().unwrap()).unwrap();
    let first = core_org_tree::templates::seed_id(node, "tasks", "first");
    let second = core_org_tree::templates::seed_id(node, "tasks", "second");
    let prefixes = core_model::Prefixes::of([("tasks", crate::testing::test_prefix("tasks").as_str())]);
    let second = prefixes.wire("tasks", &second.to_string());
    let (status, record) = h
        .get(&api_path(&h.b, &format!("tasks/{second}")), &h.b, h.b.admin)
        .await;
    assert_eq!(status, StatusCode::OK, "{record}");
    assert_eq!(
        record["data"]["relationships"]["follows"]["data"]["id"],
        json!(first.to_string()),
        "{record}"
    );
}
