//! Admin as views against a real Postgres and the core process (spec p2/41 → test map): the
//! setup-grade rule on route writes and manifest reads, the manifest's schema drop, reserved view
//! names, the chrome outlet, author limits and revert on every `ui-*` type.

use super::*;

fn header(id: &str) -> Value {
    json!({"kind": "component", "id": id, "type": "kn.page-header", "componentVersion": "1.0.0",
           "props": {"title": "Page"}, "slots": {}, "events": {}})
}

fn outlet(extra: Value) -> Value {
    let mut node = json!({"kind": "component", "id": "outlet", "type": "kn.outlet", "componentVersion": "1.0.0",
           "props": {}, "slots": {}, "events": {}});
    node.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
    node
}

fn definition(nodes: Value) -> Value {
    json!({"schemaVersion": 1, "state": {}, "sources": {}, "actions": {}, "nodes": nodes})
}

fn error_at<'a>(body: &'a Value, code: &str) -> &'a Value {
    let errors = body["errors"].as_array().unwrap();
    let error = errors.iter().find(|error| error["code"] == json!(code));
    error.unwrap_or_else(|| panic!("no {code} in {body}"))
}

fn pointer(body: &Value, code: &str) -> String {
    error_at(body, code)["source"]["pointer"].as_str().unwrap().to_owned()
}

impl Harness {
    async fn row_id(&self, tenant: &T, table: &str, name: &str) -> Uuid {
        let sql = match table {
            "ui_route" => "SELECT id FROM ui_route WHERE tenant_id = $1 AND name = $2",
            "ui_setup_category" => "SELECT id FROM ui_setup_category WHERE tenant_id = $1 AND name = $2",
            "ui_menu" => "SELECT id FROM ui_menu WHERE tenant_id = $1 AND name = $2",
            "ui_view" => "SELECT id FROM ui_view WHERE tenant_id = $1 AND name = $2",
            "ui_theme" => "SELECT id FROM ui_theme WHERE tenant_id = $1 AND name = $2",
            "ui_slot_assignment" => "SELECT id FROM ui_slot_assignment WHERE tenant_id = $1 AND name = $2",
            other => panic!("no table {other}"),
        };
        let mut admin = self.tdb.admin().await;
        sqlx::query_scalar(sql)
            .bind(tenant.uuid())
            .bind(name)
            .fetch_one(&mut admin)
            .await
            .unwrap()
    }

    /// Trusted SQL on `tenant` (`$1`), one statement each.
    async fn trusted(&self, tenant: &T, statements: &[&'static str]) {
        let mut admin = self.tdb.admin().await;
        for statement in statements {
            sqlx::query(*statement)
                .bind(tenant.uuid())
                .execute(&mut admin)
                .await
                .unwrap();
        }
    }

    async fn latest_version(&self, tenant: &T, id: Uuid) -> i64 {
        let mut admin = self.tdb.admin().await;
        sqlx::query_scalar::<_, Option<i32>>(
            "SELECT max(version_number) FROM record_version WHERE tenant_id = $1 AND record_id = $2",
        )
        .bind(tenant.uuid())
        .bind(id)
        .fetch_one(&mut admin)
        .await
        .unwrap()
        .map(i64::from)
        .unwrap_or_else(|| panic!("no version of {id}"))
    }
}

/// R6 (X13): a setup route cannot list a member's permission, alone or beside a setup-grade one.
#[sqlx::test(migrations = false)]
async fn a_setup_route_cannot_open_to_a_member_permission(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    for permissions in [
        json!(["API_ACCESS"]),
        json!(["MANAGE_LISTVIEWS"]),
        json!(["VIEW_SETUP", "API_ACCESS"]),
    ] {
        let row = json!({"name": "tenant.setup", "path": "/mine", "area": "setup", "chrome": "setup",
                         "target": {"kind": "component", "ref": "shell.app-home"}, "permissions": permissions});
        let (status, body) = h.post(&h.a, h.a.admin, "ui-routes", row).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert_eq!(pointer(&body, "routeSetupPermission"), "/data/attributes/permissions");
    }
}

/// R6, R12: rows a SQL edit opened to a member, or broke, never open and never fail the manifest.
#[sqlx::test(migrations = false)]
async fn a_setup_route_opened_to_a_member_by_sql_stays_closed(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let member = h.user(&h.a, "member@a.example.com", "Standard User").await;
    h.trusted(
        &h.a,
        &[
            "INSERT INTO ui_route (id, tenant_id, name, path, area, chrome, target, permissions, updated_at) VALUES \
         (gen_random_uuid(), $1, 'acc.member', '/acc-member', 'setup', 'setup', \
           '{\"kind\":\"component\",\"ref\":\"shell.app-home\"}', '[\"API_ACCESS\"]', now()), \
         (gen_random_uuid(), $1, 'acc.mixed', '/acc-mixed', 'setup', 'setup', \
           '{\"kind\":\"component\",\"ref\":\"shell.app-home\"}', '[\"MANAGE_LISTVIEWS\",\"MANAGE_USERS\"]', now()), \
         (gen_random_uuid(), $1, 'acc.typed', '/acc-typed', 'app', 'app', \
           '{\"kind\":\"component\",\"ref\":\"shell.app-home\"}', '\"VIEW_SETUP\"', now()), \
         (gen_random_uuid(), $1, 'acc.target', '/acc-target', 'app', 'app', \
           '{\"kind\":\"teleport\"}', null, now())",
        ],
    )
    .await;
    let names = |body: &Value| -> Vec<String> {
        body["included"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|item| item["attributes"]["name"].as_str())
            .filter(|name| name.starts_with("acc."))
            .map(str::to_owned)
            .collect()
    };
    let admin = h.manifest(&h.a, h.a.admin).await;
    assert_eq!(names(&admin), ["acc.mixed"], "only the setup-grade name opens it");
    let mixed = admin["included"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["attributes"]["name"] == "acc.mixed")
        .unwrap();
    assert_eq!(mixed["attributes"]["permissions"], json!(["MANAGE_USERS"]));
    let body = h.manifest(&h.a, member).await;
    assert!(names(&body).is_empty(), "{body}");
}

/// R29: a tenant cannot take a name under `core.` or a module's prefix.
#[sqlx::test(migrations = false)]
async fn a_tenant_cannot_take_a_seeded_view_name(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    for name in ["core.mine", "notify.mine", "kn-notify.mine"] {
        let attributes = json!({"name": name, "displayName": "Mine", "definition": definition(json!([header("t")]))});
        let (status, body) = h.post(&h.a, h.a.admin, "ui-views", attributes).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert_eq!(pointer(&body, "viewNameReserved"), "/data/attributes/name");
    }
    let attributes =
        json!({"name": "tenant.mine", "displayName": "Mine", "definition": definition(json!([header("t")]))});
    let (status, body) = h.post(&h.a, h.a.admin, "ui-views", attributes).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}

/// R24: the published chrome keeps exactly one visible outlet; an outlet is a setup view's, once.
#[sqlx::test(migrations = false)]
async fn the_chrome_must_keep_its_outlet(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let two = json!({"name": "tenant.two", "displayName": "Two", "area": "setup",
        "definition": definition(json!([outlet(json!({})), outlet(json!({"id": "again"}))]))});
    let (status, body) = h.post(&h.a, h.a.admin, "ui-views", two).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(pointer(&body, "VIEW_CHROME_OUTLET"), "/data/attributes/definition");

    let chrome = json!({"name": "tenant.chrome", "displayName": "Chrome", "area": "setup", "published": true,
        "definition": definition(json!([header("title"), outlet(json!({}))]))});
    let (status, body) = h.post(&h.a, h.a.admin, "ui-views", chrome).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    // The package's chrome, as seeded.
    let id = h.row_id(&h.a, "ui_view", "core.chrome.setup").await.to_string();
    for nodes in [
        json!([header("title")]),
        json!([header("title"), outlet(json!({"visible": false}))]),
    ] {
        let (status, body) = h
            .patch(
                &h.a,
                h.a.admin,
                "ui-views",
                &id,
                json!({"definition": definition(nodes)}),
            )
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert_eq!(pointer(&body, "VIEW_CHROME_OUTLET"), "/data/attributes/definition");
    }
    let (status, body) = h
        .patch(
            &h.a,
            h.a.admin,
            "ui-views",
            &id,
            json!({"definition": definition(json!([outlet(json!({})), header("title")]))}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

/// R16: an author places only what they could do themselves, on a view and on a route.
#[sqlx::test(migrations = false)]
async fn an_author_cannot_place_what_they_may_not_do(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let author = h.user(&h.a, "author@a.example.com", "Solution Manager").await;
    h.trusted(
        &h.a,
        &["UPDATE component SET author_permission = 'MANAGE_USERS' \
           WHERE tenant_id = $1 AND key IN ('kn.page-header', 'shell.app-home')"],
    )
    .await;
    let view = json!({"name": "tenant.page", "displayName": "Page", "definition": definition(json!([header("t")]))});
    let (status, body) = h.post(&h.a, author, "ui-views", view.clone()).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(
        pointer(&body, "VIEW_AUTHOR_NOT_PERMITTED"),
        "/data/attributes/definition/nodes/0"
    );
    let route = json!({"name": "tenant.home", "path": "/home-2", "area": "app", "chrome": "app",
                       "target": {"kind": "component", "ref": "shell.app-home"}});
    let (status, body) = h.post(&h.a, author, "ui-routes", route.clone()).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(pointer(&body, "VIEW_AUTHOR_NOT_PERMITTED"), "/data/attributes/target");
    assert_eq!(
        h.count(
            "SELECT count(*) FROM ui_view WHERE tenant_id = $1 AND name = 'tenant.page'",
            &h.a
        )
        .await,
        0,
        "nothing written"
    );

    // The admin holds it; afterwards the author may edit around the node without placing it.
    let (status, body) = h.post(&h.a, h.a.admin, "ui-views", view).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let id = body["data"]["id"].as_str().unwrap().to_owned();
    let (status, body) = h
        .patch(&h.a, author, "ui-views", &id, json!({"displayName": "Renamed"}))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = h
        .patch(
            &h.a,
            author,
            "ui-views",
            &id,
            json!({"definition": definition(json!([]))}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "removing a node is free: {body}");
    let (status, body) = h.post(&h.a, h.a.admin, "ui-routes", route).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}

/// C8, R20: `_revert` works on every `ui-*` type of this slice, and a category a route names
/// cannot be deleted.
#[sqlx::test(migrations = false)]
async fn every_ui_type_reverts(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let tokens = core_model::protocol::schema(core_metadata::theme::TOKENS_SCHEMA_ID)
        .unwrap()
        .document["examples"][0]
        .clone();
    let page = json!({"name": "tenant.page", "displayName": "Page", "published": true,
                      "definition": definition(json!([header("t")]))});
    let (status, body) = h.post(&h.a, h.a.admin, "ui-views", page).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    for (collection, attributes) in [
        (
            "ui-themes",
            json!({"name": "brand", "displayName": "Brand", "tokens": tokens}),
        ),
        (
            "ui-slot-assignments",
            json!({"name": "tenant.row", "slot": "shell.overlay", "title": "Row",
                   "target": {"kind": "view", "ref": "tenant.page"}}),
        ),
    ] {
        let (status, body) = h.post(&h.a, h.a.admin, collection, attributes).await;
        assert_eq!(status, StatusCode::CREATED, "{collection}: {body}");
    }
    for (collection, table, name, field) in [
        ("ui-routes", "ui_route", "core.collections", "title"),
        ("ui-setup-categories", "ui_setup_category", "dataModel", "displayName"),
        ("ui-menus", "ui_menu", "default", "displayName"),
        ("ui-views", "ui_view", "core.views", "displayName"),
        ("ui-themes", "ui_theme", "brand", "displayName"),
        ("ui-slot-assignments", "ui_slot_assignment", "tenant.row", "title"),
    ] {
        let id = h.row_id(&h.a, table, name).await;
        let version = h.latest_version(&h.a, id).await;
        let (status, body) = h
            .patch(&h.a, h.a.admin, collection, &id.to_string(), json!({field: "Changed"}))
            .await;
        assert_eq!(status, StatusCode::OK, "{collection}: {body}");
        let path = format!("/{}/api/{collection}/{id}/_revert", h.a.slug);
        let revert = json!({"data": {"type": "metadata-reverts", "attributes": {"version": version}}});
        let (status, body) = h.call(Method::POST, &path, &h.a, Some(h.a.admin), Some(revert)).await;
        assert_eq!(status, StatusCode::CREATED, "{collection}: {body}");
        let (status, body) = h
            .get(&format!("/{}/api/{collection}/{id}", h.a.slug), &h.a, h.a.admin)
            .await;
        assert_eq!(status, StatusCode::OK, "{collection}: {body}");
        assert_ne!(body["data"]["attributes"][field], json!("Changed"), "{collection}");
    }
    let id = h.row_id(&h.a, "ui_setup_category", "dataModel").await.to_string();
    let (status, body) = h.delete(&h.a, h.a.admin, "ui-setup-categories", &id).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    let blank = json!({"name": "mine", "displayName": " ", "group": "core"});
    let (status, body) = h.post(&h.a, h.a.admin, "ui-setup-categories", blank).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(pointer(&body, "categoryBlank"), "/data/attributes/displayName");
}

/// A published view whose `run` action launches `flow` (spec p3/12 C13).
fn launching(name: &str, flow: Value) -> Value {
    let mut definition = definition(json!([header("title")]));
    definition["actions"] =
        json!({"run": {"kind": "invoke", "adapter": "flow", "operation": "flow.launch", "input": {"flow": flow}}});
    json!({"name": name, "displayName": "Launch", "published": true, "definition": definition})
}

/// A manual flow `name` of `a`, written by its admin.
async fn manual_flow(h: &Harness, name: &str) -> String {
    let flow = json!({"name": name, "displayName": "Escalate", "trigger": {"type": "manual", "config": {}},
        "definition": {"startAt": "Done", "states": {"Done": {"type": "succeed"}}}});
    let (status, body) = h.post(&h.a, h.a.admin, "flows", flow).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    resource_id(&body)
}

/// Kn-dev spec p3/12 C13: adding or changing a `flow.launch` needs `MANAGE_WORKFLOWS` now,
/// checked before the save checks, so an author without it learns no flow name; removing one is
/// free. With it, an unknown flow is `VIEW_ACTION_UNRESOLVED` and a bound one `VIEW_ACTION_INVALID`.
#[sqlx::test(migrations = false)]
async fn flow_launch_needs_manage_workflows_before_its_checks(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    manual_flow(&h, "escalate").await;
    let author = h.user(&h.a, "author@a.example.com", "Solution Manager").await;
    for flow in [json!("escalate"), json!("no-such-flow"), json!({"$route": "flow"})] {
        let (status, body) = h.post(&h.a, author, "ui-views", launching("tenant.launch", flow)).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
        assert_eq!(
            pointer(&body, "VIEW_AUTHOR_NOT_PERMITTED"),
            "/data/attributes/definition/actions/run"
        );
        assert_eq!(body["errors"].as_array().unwrap().len(), 1, "{body}");
    }

    let (status, body) = h
        .post(
            &h.a,
            h.a.admin,
            "ui-views",
            launching("tenant.missing", json!("no-such-flow")),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert!(body.to_string().contains("VIEW_ACTION_UNRESOLVED"), "{body}");
    let (status, body) = h
        .post(
            &h.a,
            h.a.admin,
            "ui-views",
            launching("tenant.bound", json!({"$route": "flow"})),
        )
        .await;
    assert!(status.is_client_error(), "{body}");
    assert!(body.to_string().contains("VIEW_ACTION_INVALID"), "{body}");

    let (status, body) = h
        .post(
            &h.a,
            h.a.admin,
            "ui-views",
            launching("tenant.launch", json!("escalate")),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let id = resource_id(&body);
    // The author may still edit the rest of the view, and remove the launch.
    let (status, body) = h
        .patch(&h.a, author, "ui-views", &id, json!({"displayName": "Renamed"}))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = h
        .patch(
            &h.a,
            author,
            "ui-views",
            &id,
            json!({"definition": definition(json!([header("title")]))}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

/// Kn-dev spec p3/12 C13: a literal launched flow is a graph edge, so deleting it is `IN_USE`.
#[sqlx::test(migrations = false)]
async fn flow_launch_is_a_graph_edge(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let flow = manual_flow(&h, "escalate").await;
    let (status, body) = h
        .post(
            &h.a,
            h.a.admin,
            "ui-views",
            launching("tenant.launch", json!("escalate")),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, body) = h.delete(&h.a, h.a.admin, "flows", &flow).await;
    assert_eq!((status, code(&body)), (StatusCode::CONFLICT, "IN_USE"), "{body}");
}
