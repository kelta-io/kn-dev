//! Route rows against a real Postgres and the core process (spec p2/33 → test map).

use super::*;

const ROUTES: &str = "ui-routes";

fn view_definition() -> Value {
    json!({"schemaVersion": 1, "state": {}, "sources": {}, "actions": {}, "nodes": [{
        "kind": "component", "id": "title", "type": "kn.page-header", "componentVersion": "1.0.0",
        "props": {"title": "Page"}, "slots": {}, "events": {},
    }]})
}

fn home(name: &str, path: &str) -> Value {
    json!({"name": name, "path": path, "area": "app", "chrome": "app",
           "target": {"kind": "component", "ref": "shell.app-home"}})
}

fn refused(reply: &(StatusCode, Value), code: &str, attribute: &str) {
    assert_eq!(reply.0, StatusCode::BAD_REQUEST, "{}", reply.1);
    let errors = reply.1["errors"].as_array().unwrap();
    let error = errors.iter().find(|error| error["code"] == json!(code));
    let error = error.unwrap_or_else(|| panic!("no {code} in {}", reply.1));
    assert_eq!(
        error["source"]["pointer"],
        json!(format!("/data/attributes/{attribute}"))
    );
}

impl Harness {
    /// A published view, as an admin saves it.
    async fn route_view(&self, tenant: &T, name: &str) {
        let attributes =
            json!({"name": name, "displayName": "Page", "published": true, "definition": view_definition()});
        let (status, body) = self.post(tenant, tenant.admin, "ui-views", attributes).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }

    async fn route(&self, tenant: &T, attributes: Value) -> (StatusCode, Value) {
        self.post(tenant, tenant.admin, ROUTES, attributes).await
    }
}

/// R10, R21: a route write and a view writer cannot cross: the write waits at the tenant fence and
/// judges the committed view.
#[sqlx::test(migrations = false)]
async fn route_write_takes_the_tenant_fence(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    h.route_view(&h.a, "tenant.page").await;
    let scope = h.scope(&h.a).await;
    let mut writer =
        h.db.begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    writer.ui_input_shared().await.unwrap();
    writer.security_metadata_exclusive(scope.id()).await.unwrap();
    sqlx::query("UPDATE ui_view SET published = false WHERE name = 'tenant.page'")
        .execute(writer.conn())
        .await
        .unwrap();
    let row = json!({"name": "tenant.fenced", "path": "/fenced", "area": "app", "chrome": "app",
                     "target": {"kind": "view", "ref": "tenant.page"}});
    let route = h.route(&h.a, row);
    let commit = async {
        tokio::time::sleep(Duration::from_millis(400)).await;
        writer.commit().await.unwrap();
    };
    let (reply, ()) = tokio::join!(route, commit);
    refused(&reply, "routeTargetUnavailable", "target");
}

/// R10: two writes whose paths match the same URLs leave one winner, whichever commits first.
#[sqlx::test(migrations = false)]
async fn route_collision_race_one_winner(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (first, second) = tokio::join!(
        h.route(&h.a, home("tenant.first", "/race/:x")),
        h.route(&h.a, home("tenant.second", "/race/:y")),
    );
    let (won, lost) = if first.0 == StatusCode::CREATED {
        (first, second)
    } else {
        (second, first)
    };
    assert_eq!(won.0, StatusCode::CREATED, "{}", won.1);
    refused(&lost, "routePathCollision", "path");
}

/// R20: a row that reached the table without the validator still holds no setup code for anyone
/// outside the setup area.
#[sqlx::test(migrations = false)]
async fn manifest_drops_setup_rows_that_bypassed_the_validator(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let mut admin = h.tdb.admin().await;
    for (name, path, chrome, target) in [
        (
            "acc.code",
            "/acc-code",
            "app",
            r#"{"kind":"component","ref":"kn.search-settings"}"#,
        ),
        (
            "acc.chrome",
            "/acc-chrome",
            "setup",
            r#"{"kind":"component","ref":"shell.app-home"}"#,
        ),
        ("acc.view", "/acc-view", "app", r#"{"kind":"view","ref":"core.views"}"#),
        (
            "acc.param",
            "/acc-param",
            "app",
            r#"{"kind":"component","ref":"shell.app-home","params":{"page":"kn.setup-tabs"}}"#,
        ),
    ] {
        sqlx::query(
            "INSERT INTO ui_route (id, tenant_id, name, path, area, chrome, target, updated_at) \
             VALUES (gen_random_uuid(), $1, $2, $3, 'app', $4, $5::jsonb, now())",
        )
        .bind(h.a.uuid())
        .bind(name)
        .bind(path)
        .bind(chrome)
        .bind(target)
        .execute(&mut admin)
        .await
        .unwrap();
    }
    let body = h.manifest(&h.a, h.a.admin).await;
    let names: Vec<&str> = body["included"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|item| item["attributes"]["name"].as_str())
        .filter(|name| name.starts_with("acc."))
        .collect();
    assert!(names.is_empty(), "{names:?}");
}

/// R24: `ui-routes` reads need `VIEW_SETUP`; a member reads routes only through the manifest.
#[sqlx::test(migrations = false)]
async fn a_member_reads_routes_only_through_the_manifest(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let member = h.user(&h.a, "member@tenant-a.example.com", "Standard User").await;
    let (status, _) = h.get(&format!("/{}/api/{ROUTES}", h.a.slug), &h.a, member).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = h.get(&format!("/{}/api/{ROUTES}", h.a.slug), &h.a, h.a.admin).await;
    assert_eq!(status, StatusCode::OK);
    assert!(h.manifest(&h.a, member).await["data"]["attributes"]["version"].is_string());
}

/// R25: the stamp is per caller and follows the document: a saved route moves it for the callers
/// who get the row, and a row a caller does not get leaves theirs alone.
#[sqlx::test(migrations = false)]
async fn the_stamp_follows_the_callers_document(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let member = h.user(&h.a, "member@tenant-a.example.com", "Standard User").await;
    let version = async |user| h.manifest(&h.a, user).await["data"]["attributes"]["version"].clone();
    let (admin_before, member_before) = (version(h.a.admin).await, version(member).await);
    assert_ne!(admin_before, member_before);
    assert_eq!(version(h.a.admin).await, admin_before, "equal documents, equal stamps");

    let mut private = home("tenant.private", "/private-page");
    private["permissions"] = json!(["MANAGE_USERS"]);
    let reply = h.route(&h.a, private).await;
    assert_eq!(reply.0, StatusCode::CREATED, "{}", reply.1);
    assert_ne!(version(h.a.admin).await, admin_before);
    assert_eq!(version(member).await, member_before);
}

/// R15: disabling a route an enabled redirect names answers `409 IN_USE` with the redirect.
#[sqlx::test(migrations = false)]
async fn disabling_a_redirect_target_is_in_use(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let reply = h.route(&h.a, home("tenant.target", "/target-page")).await;
    assert_eq!(reply.0, StatusCode::CREATED, "{}", reply.1);
    let id = reply.1["data"]["id"].as_str().unwrap().to_owned();
    let redirect = json!({"name": "tenant.jump", "path": "/jump-page", "area": "app", "chrome": "app",
                          "target": {"kind": "redirect", "ref": "tenant.target"}});
    let reply = h.route(&h.a, redirect).await;
    assert_eq!(reply.0, StatusCode::CREATED, "{}", reply.1);
    let (status, body) = h.patch(&h.a, h.a.admin, ROUTES, &id, json!({"enabled": false})).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["errors"][0]["code"], json!("IN_USE"));
    assert!(body.to_string().contains("tenant.jump"), "{body}");
}

/// R35: a foreign row id answers `404`.
#[sqlx::test(migrations = false)]
async fn a_foreign_route_is_not_found(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let reply = h.route(&h.a, home("tenant.mine", "/mine-page")).await;
    assert_eq!(reply.0, StatusCode::CREATED, "{}", reply.1);
    let id = reply.1["data"]["id"].as_str().unwrap();
    let path = format!("/{}/api/{ROUTES}/{id}", h.b.slug);
    let (status, _) = h.get(&path, &h.b, h.b.admin).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}
