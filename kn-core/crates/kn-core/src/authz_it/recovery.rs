//! Spec p2/41's recovery against a real Postgres, NATS and the core process: safe mode (R23, C10),
//! the packaged read with `packageUpdate` (R25, C9), reset (R21, R26, R27) and `kn ui reset`
//! (R22).

use std::collections::BTreeSet;

use super::*;

impl Harness {
    async fn safe(&self, tenant: &T, user: Uuid, rest: &str) -> (StatusCode, Value) {
        self.get(&format!("/{}/api/ui/safe/{rest}", tenant.slug), tenant, user)
            .await
    }

    async fn reset(&self, tenant: &T, user: Uuid, attributes: Value) -> (StatusCode, Value) {
        let path = format!("/{}/api/admin/config/item-resets", tenant.slug);
        let body = json!({"data": {"type": "config-item-resets", "attributes": attributes}});
        self.call(Method::POST, &path, tenant, Some(user), Some(body)).await
    }

    async fn exec(&self, statement: &'static str, tenant: &T) {
        let mut admin = self.tdb.admin().await;
        sqlx::query(statement)
            .bind(tenant.uuid())
            .execute(&mut admin)
            .await
            .unwrap();
    }

    async fn description(&self, tenant: &T, view: &str) -> Option<String> {
        let mut admin = self.tdb.admin().await;
        sqlx::query_scalar("SELECT description FROM ui_view WHERE tenant_id = $1 AND name = $2")
            .bind(tenant.uuid())
            .bind(view)
            .fetch_optional(&mut admin)
            .await
            .unwrap()
            .flatten()
    }

    /// The names `statement` (bound to `tenant`) selects.
    async fn names(&self, statement: &'static str, tenant: &T) -> BTreeSet<String> {
        let mut admin = self.tdb.admin().await;
        sqlx::query_scalar(statement)
            .bind(tenant.uuid())
            .fetch_all(&mut admin)
            .await
            .unwrap()
            .into_iter()
            .collect()
    }

    /// `core.views`' packaged description.
    fn packaged_description(&self) -> Option<String> {
        let node = core_metadata::graph::NodeId::new("ui-views", "core.views");
        core_metadata::packaged::embedded(&self.registry, "core", &node)
            .and_then(|p| p.form.get("description").and_then(Value::as_str).map(str::to_owned))
    }

    /// Every `ui-*` row of `tenant` removed by SQL: a tenant whose admin rows are all broken.
    async fn wipe_ui_rows(&self, tenant: &T) {
        let mut admin = self.tdb.admin().await;
        for statement in [
            "DELETE FROM ui_route WHERE tenant_id = $1",
            "DELETE FROM ui_setup_category WHERE tenant_id = $1",
            "DELETE FROM ui_menu WHERE tenant_id = $1",
            "DELETE FROM ui_view WHERE tenant_id = $1",
            "DELETE FROM ui_slot_assignment WHERE tenant_id = $1",
        ] {
            sqlx::query(statement)
                .bind(tenant.uuid())
                .execute(&mut admin)
                .await
                .unwrap();
        }
    }
}

fn included_names(body: &Value, kind: &str) -> Vec<String> {
    body["included"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|r| r["type"] == json!(kind))
        .filter_map(|r| r["attributes"]["name"].as_str().map(str::to_owned))
        .collect()
}

/// R23: with every tenant `ui-*` row gone, the normal manifest has no setup route and the safe
/// one still gives the seeded admin screens, so the safe manifest read none of them.
#[sqlx::test(migrations = false)]
async fn safe_manifest_reads_no_tenant_ui_row(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (status, normal) = h.get(&format!("/{}/api/ui/manifest", h.a.slug), &h.a, h.a.admin).await;
    assert_eq!(status, StatusCode::OK, "{normal}");
    assert_eq!(normal["data"]["attributes"]["safeModeAvailable"], json!(true));
    let (status, before) = h.safe(&h.a, h.a.admin, "manifest").await;
    assert_eq!(status, StatusCode::OK, "{before}");

    h.wipe_ui_rows(&h.a).await;
    let (_, normal) = h.get(&format!("/{}/api/ui/manifest", h.a.slug), &h.a, h.a.admin).await;
    assert!(included_names(&normal, "ui-routes").is_empty(), "{normal}");

    let response = h
        .send(
            Method::GET,
            &format!("/{}/api/ui/safe/manifest", h.a.slug),
            &h.a,
            Some(h.a.admin),
            None,
        )
        .await;
    assert_eq!(response.headers()["cache-control"].to_str().unwrap(), "no-store");
    let (status, safe) = read(response).await;
    assert_eq!(status, StatusCode::OK, "{safe}");
    assert_eq!(safe, before, "the tenant's rows are not an input");
    let routes = included_names(&safe, "ui-routes");
    assert!(routes.contains(&"core.setup".to_owned()), "{routes:?}");
    assert!(!included_names(&safe, "ui-setup-categories").is_empty(), "{safe}");
    let attributes = &safe["data"]["attributes"];
    assert_eq!(attributes["safeModeAvailable"], json!(true));
    assert!(attributes["version"].as_str().unwrap().len() == 64);
    assert!(attributes["messagesVersion"].as_str().unwrap().len() == 64);

    let (status, view) = h.safe(&h.a, h.a.admin, "views/core.views").await;
    assert_eq!(status, StatusCode::OK, "{view}");
    assert_eq!(view["data"]["type"], json!("view-renders"));
    assert_eq!(view["data"]["attributes"]["area"], json!("setup"));
    assert!(view["data"]["attributes"]["definition"].is_object(), "{view}");
}

/// R23, Q3: safe mode is the same `404` to a caller without `CUSTOMIZE_APPLICATION` or a grant,
/// on every route, and the manifest says so.
#[sqlx::test(migrations = false)]
async fn safe_mode_is_not_found_for_a_member(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let member = h.user(&h.a, "member@tenant-a.example.com", "Standard User").await;
    let (_, manifest) = h.get(&format!("/{}/api/ui/manifest", h.a.slug), &h.a, member).await;
    assert_eq!(manifest["data"]["attributes"]["safeModeAvailable"], json!(false));
    let mut answers = Vec::new();
    for rest in ["manifest", "views/core.views", "views/no.such.view", "messages"] {
        let (status, body) = h.safe(&h.a, member, rest).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{rest}: {body}");
        answers.push(body["errors"][0]["code"].clone());
    }
    let path = format!("/{}/api/ui/safe/entries", h.a.slug);
    let entry = json!({"data": {"type": "ui-safe-entries", "attributes": {}}});
    let (status, body) = h.call(Method::POST, &path, &h.a, Some(member), Some(entry)).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    answers.push(body["errors"][0]["code"].clone());
    assert!(answers.iter().all(|code| *code == json!("NOT_FOUND")), "{answers:?}");
}

/// R23: the safe view is the packaged one, whatever the tenant's row holds; a name the package
/// lacks is `VIEW_NOT_FOUND`; the catalog is the packaged copy.
#[sqlx::test(migrations = false)]
async fn safe_view_is_the_packaged_one(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (_, packaged) = h.safe(&h.a, h.a.admin, "views/core.views").await;
    let mut admin = h.tdb.admin().await;
    sqlx::query("UPDATE ui_view SET definition = '{\"broken\": true}', updated_at = now() WHERE tenant_id = $1 AND name = 'core.views'")
        .bind(h.a.uuid())
        .execute(&mut admin)
        .await
        .unwrap();
    let (status, safe) = h.safe(&h.a, h.a.admin, "views/core.views").await;
    assert_eq!(status, StatusCode::OK, "{safe}");
    let link = format!("/{}/api/ui/safe/views/core.views", h.a.slug);
    assert_eq!(safe["data"]["links"]["self"], json!(link), "{safe}");
    assert_eq!(
        safe["data"]["attributes"]["contentHash"], packaged["data"]["attributes"]["contentHash"],
        "{safe}"
    );
    let (status, missing) = h.safe(&h.a, h.a.admin, "views/no.such.view").await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{missing}");
    assert_eq!(missing["errors"][0]["code"], json!("VIEW_NOT_FOUND"));
    let (status, catalog) = h.safe(&h.a, h.a.admin, "messages").await;
    assert_eq!(status, StatusCode::OK, "{catalog}");
    assert_eq!(catalog["data"]["type"], json!("ui-message-catalogs"));
    assert_eq!(catalog["data"]["attributes"]["locale"], json!("en"));
    assert!(catalog["data"]["attributes"]["messages"].is_object());
}

/// Spec p2/40 C9: an entry of a foreign type is `409 TYPE_CONFLICT`, as on every create.
#[sqlx::test(migrations = false)]
async fn a_safe_mode_entry_of_another_type_conflicts(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let path = format!("/{}/api/ui/safe/entries", h.a.slug);
    let entry = json!({"data": {"type": "conformance-wrong-type", "attributes": {}}});
    let (status, body) = h.call(Method::POST, &path, &h.a, Some(h.a.admin), Some(entry)).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["errors"][0]["code"], json!("TYPE_CONFLICT"), "{body}");
    assert_eq!(body["errors"][0]["source"]["pointer"], json!("/data/type"), "{body}");
}

/// R23: an entry is audited through the audit queue and stored. Needs `ui.safe-mode.entered` in kn-sdk-rust's
/// audit catalog (vendored from kn-protocol's `event-types.v1.yaml`).
#[sqlx::test(migrations = false)]
async fn a_safe_mode_entry_is_audited(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let path = format!("/{}/api/ui/safe/entries", h.a.slug);
    let entry = json!({"data": {"type": "ui-safe-entries", "attributes": {}}});
    let (status, body) = h.call(Method::POST, &path, &h.a, Some(h.a.admin), Some(entry)).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert!(body["data"]["attributes"]["enteredAt"].is_string(), "{body}");
    // The running service's relay publishes it and its audit writer stores it.
    let mut admin = h.tdb.admin().await;
    let mut events = 0_i64;
    for _ in 0..100 {
        events = sqlx::query_scalar(
            "SELECT count(*) FROM audit_event WHERE tenant_id = $1 AND event_type = 'ui.safe-mode.entered'",
        )
        .bind(h.a.uuid())
        .fetch_one(&mut admin)
        .await
        .unwrap();
        if events > 0 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert_eq!(events, 1);
}

/// R25, C9: `config-items` carry `packageUpdate`; a package row's packaged item form is served
/// and a tenant row has none.
#[sqlx::test(migrations = false)]
async fn the_packaged_item_is_served(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let items = format!(
        "/{}/api/admin/config/types/ui-views/items?filter[key]=core.views",
        h.a.slug
    );
    let (status, listed) = h.get(&items, &h.a, h.a.admin).await;
    assert_eq!(status, StatusCode::OK, "{listed}");
    assert_eq!(listed["data"][0]["attributes"]["packageUpdate"], json!(false));
    assert_eq!(listed["data"][0]["attributes"]["deleted"], json!(false));

    let path = format!(
        "/{}/api/admin/config/types/ui-views/items/core.views/packaged",
        h.a.slug
    );
    let (status, packaged) = h.get(&path, &h.a, h.a.admin).await;
    assert_eq!(status, StatusCode::OK, "{packaged}");
    assert_eq!(packaged["data"]["type"], json!("packaged-config-items"));
    assert_eq!(packaged["data"]["id"], json!("ui-views/core.views"));
    assert_eq!(packaged["data"]["attributes"]["item"]["name"], json!("core.views"));

    // A row the tenant deleted still has packaged content to diff against.
    let mut admin = h.tdb.admin().await;
    sqlx::query("DELETE FROM ui_view WHERE tenant_id = $1 AND name = 'core.views'")
        .bind(h.a.uuid())
        .execute(&mut admin)
        .await
        .unwrap();
    let (status, _) = h.get(&path, &h.a, h.a.admin).await;
    assert_eq!(status, StatusCode::OK);
    // The items list keeps it, key only, so the recovery screen can offer Reset.
    let (status, listed) = h.get(&items, &h.a, h.a.admin).await;
    assert_eq!(status, StatusCode::OK, "{listed}");
    let row = &listed["data"][0]["attributes"];
    assert_eq!(row["key"], json!("core.views"), "{listed}");
    assert_eq!(row["deleted"], json!(true));
    assert_eq!(row["provenance"], json!("core"));
    assert_eq!(row["content"]["name"], json!("core.views"), "the packaged item form");
    assert_eq!(
        row["content"]["area"],
        json!("setup"),
        "a client filters it like any item"
    );
    assert_eq!(row["inTree"], json!(false));

    let tenant_row = format!("/{}/api/admin/config/types/ui-views/items/acc.mine/packaged", h.a.slug);
    let (status, _) = h.get(&tenant_row, &h.a, h.a.admin).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let member = h.user(&h.a, "member@tenant-a.example.com", "Standard User").await;
    let (status, _) = h.get(&path, &h.a, member).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

const EDIT_VIEW: &str =
    "UPDATE ui_view SET description = 'edited by the tenant' WHERE tenant_id = $1 AND name = 'core.views'";

fn actions(body: &Value) -> Vec<(String, String, String)> {
    body["data"]["attributes"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| {
            (
                i["configType"].as_str().unwrap().to_owned(),
                i["key"].as_str().unwrap().to_owned(),
                i["action"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

fn one(kind: &str, key: &str, action: &str) -> (String, String, String) {
    (kind.to_owned(), key.to_owned(), action.to_owned())
}

/// R21: an edited package row goes back to the package, with a new version and clean
/// provenance; a second reset is `changed: false`.
#[sqlx::test(migrations = false)]
async fn reset_puts_an_edited_row_back(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    h.exec(EDIT_VIEW, &h.a).await;
    let row = json!({"configType": "ui-views", "key": "core.views"});
    let (status, body) = h.reset(&h.a, h.a.admin, row.clone()).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["data"]["type"], json!("config-item-resets"));
    assert_eq!(body["data"]["attributes"]["changed"], json!(true));
    assert_eq!(actions(&body), [one("ui-views", "core.views", "updated")]);
    assert_eq!(h.description(&h.a, "core.views").await, h.packaged_description());
    let items = format!(
        "/{}/api/admin/config/types/ui-views/items?filter[key]=core.views",
        h.a.slug
    );
    let (_, listed) = h.get(&items, &h.a, h.a.admin).await;
    assert_eq!(listed["data"][0]["attributes"]["modified"], json!(false), "{listed}");

    let (status, again) = h.reset(&h.a, h.a.admin, row).await;
    assert_eq!(status, StatusCode::CREATED, "{again}");
    assert_eq!(again["data"]["attributes"]["changed"], json!(false));
    assert_eq!(actions(&again), [one("ui-views", "core.views", "unchanged")]);
}

/// R21 on a type with a `personalField` (`ui-menus`): the reset names no owner, so the personal-row
/// guard (spec p2/22 P1) lets the shared row back.
#[sqlx::test(migrations = false)]
async fn reset_puts_an_edited_menu_back(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    h.exec(
        "UPDATE ui_menu SET display_name = 'edited by the tenant' WHERE tenant_id = $1 AND name = 'setup'",
        &h.a,
    )
    .await;
    let (status, body) = h
        .reset(&h.a, h.a.admin, json!({"configType": "ui-menus", "key": "setup"}))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(actions(&body), [one("ui-menus", "setup", "updated")]);
    let (status, body) = h.reset(&h.a, h.a.admin, json!({"scope": "admin-ui"})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}

/// R29 beside R21: once a package view is deleted, a tenant still cannot take its reserved name
/// with content of its own; only the packaged content (what a reset writes) passes.
#[sqlx::test(migrations = false)]
async fn a_deleted_package_view_name_stays_reserved(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    h.exec("DELETE FROM ui_view WHERE tenant_id = $1 AND name = 'core.views'", &h.a)
        .await;
    let definition = json!({"schemaVersion": 1, "state": {}, "sources": {}, "actions": {}, "nodes": []});
    let attributes = json!({"name": "core.views", "displayName": "Mine", "area": "setup", "definition": definition});
    let (status, body) = h.post(&h.a, h.a.admin, "ui-views", attributes).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(body.to_string().contains("viewNameReserved"), "{body}");
}

/// R21, D7: a deleted package row is re-created and recorded `CREATED` with its new id.
#[sqlx::test(migrations = false)]
async fn reset_recreates_a_deleted_row(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    h.exec("DELETE FROM ui_view WHERE tenant_id = $1 AND name = 'core.views'", &h.a)
        .await;
    let (status, body) = h
        .reset(&h.a, h.a.admin, json!({"configType": "ui-views", "key": "core.views"}))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(actions(&body), [one("ui-views", "core.views", "created")]);
    let mut admin = h.tdb.admin().await;
    let (ownership, recorded): (String, Uuid) = sqlx::query_as(
        "SELECT ownership, resource_id FROM package_resource \
         WHERE tenant_id = $1 AND resource_type = 'ui-views' AND natural_key = 'core.views'",
    )
    .bind(h.a.uuid())
    .fetch_one(&mut admin)
    .await
    .unwrap();
    let id: Uuid = sqlx::query_scalar("SELECT id FROM ui_view WHERE tenant_id = $1 AND name = 'core.views'")
        .bind(h.a.uuid())
        .fetch_one(&mut admin)
        .await
        .unwrap();
    assert_eq!((ownership.as_str(), recorded), ("CREATED", id));
}

/// R21: an `ADOPTED` row has no packaged content this binary owns (`409`), an unknown key is
/// `404`, a stale `If-Match` is refused, and a member without the right is `403`.
#[sqlx::test(migrations = false)]
async fn reset_refuses_what_it_cannot_reset(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let row = json!({"configType": "ui-views", "key": "core.views"});
    let member = h.user(&h.a, "member@tenant-a.example.com", "Standard User").await;
    let (status, body) = h.reset(&h.a, member, row.clone()).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    let (status, body) = h.reset(&h.a, member, json!({"scope": "admin-ui"})).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");

    let (status, body) = h
        .reset(
            &h.a,
            h.a.admin,
            json!({"configType": "ui-views", "key": "no.such.view"}),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");

    h.exec(EDIT_VIEW, &h.a).await;
    let path = format!("/{}/api/admin/config/item-resets", h.a.slug);
    let body = json!({"data": {"type": "config-item-resets", "attributes": row}});
    let assertion = h.running.assertion(h.a.uuid(), Some(h.a.admin), "POST", &path);
    let response = h
        .http
        .post(h.running.url(&path))
        .header(kn_service::assertion::HEADER, assertion)
        .header("content-type", "application/vnd.api+json")
        .header("if-match", "\"stale\"")
        .body(body.to_string())
        .send()
        .await
        .unwrap();
    let (status, stale) = read(response).await;
    assert_eq!(status, StatusCode::CONFLICT, "{stale}");
    assert_eq!(stale["errors"][0]["code"], json!("STALE_WRITE"));

    h.exec(
        "UPDATE package_resource SET ownership = 'ADOPTED' WHERE tenant_id = $1 AND resource_type = 'ui-views' AND natural_key = 'core.views'",
        &h.a,
    )
    .await;
    let (status, body) = h.reset(&h.a, h.a.admin, row).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["errors"][0]["code"], json!("RESET_NOT_AVAILABLE"));
    assert_eq!(
        h.description(&h.a, "core.views").await.as_deref(),
        Some("edited by the tenant")
    );
}

/// R21: an enabled tenant route on a packaged route's URLs refuses the admin-set reset, which
/// writes nothing; with `disableColliding` the tenant route is disabled and the package route
/// re-created, both reported.
#[sqlx::test(migrations = false)]
async fn admin_reset_refuses_a_collision_unless_told(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    // The package route becomes a tenant route on the same path: the package row is deleted.
    h.exec(
        "UPDATE ui_route SET id = gen_random_uuid(), name = 'tenant.audit' WHERE tenant_id = $1 AND name = 'core.setup-audit'",
        &h.a,
    )
    .await;
    h.exec(EDIT_VIEW, &h.a).await;
    let (status, body) = h.reset(&h.a, h.a.admin, json!({"scope": "admin-ui"})).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["errors"][0]["code"], json!("routePathCollision"), "{body}");
    assert_eq!(body["errors"][0]["meta"]["key"], json!("tenant.audit"), "{body}");
    assert_eq!(
        h.description(&h.a, "core.views").await.as_deref(),
        Some("edited by the tenant"),
        "nothing written"
    );

    let (status, body) = h
        .reset(&h.a, h.a.admin, json!({"scope": "admin-ui", "disableColliding": true}))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["data"]["attributes"]["scope"], json!("admin-ui"));
    let done = actions(&body);
    assert!(done.contains(&one("ui-routes", "tenant.audit", "disabled")), "{done:?}");
    assert!(
        done.contains(&one("ui-routes", "core.setup-audit", "created")),
        "{done:?}"
    );
    assert!(done.contains(&one("ui-views", "core.views", "updated")), "{done:?}");
    assert!(done.iter().any(|(_, _, a)| a == "unchanged"), "{done:?}");
    let mut sorted = done.clone();
    sorted.sort();
    assert_eq!(done, sorted, "ordered by (configType, key)");
    let mut admin = h.tdb.admin().await;
    let enabled: bool =
        sqlx::query_scalar("SELECT enabled FROM ui_route WHERE tenant_id = $1 AND name = 'tenant.audit'")
            .bind(h.a.uuid())
            .fetch_one(&mut admin)
            .await
            .unwrap();
    assert!(!enabled);
}

/// The names of the rows of `kind` the core package seeds into the admin set.
fn seeded_admin_rows(registry: &SystemCollectionRegistry, kind: &str) -> BTreeSet<String> {
    registry
        .content_packages()
        .iter()
        .flat_map(|package| &package.records)
        .filter(|file| file.collection == kind)
        .flat_map(|file| &file.records)
        .filter(|record| core_metadata::reset::in_admin_set(kind, record))
        .filter_map(|record| record.get("name").and_then(Value::as_str).map(str::to_owned))
        .collect()
}

/// R21 (kn-dev gate run 42942791189): with every seeded setup route and setup view deleted by
/// SQL, one `admin-ui` reset re-creates every one of them in one transaction, well inside the
/// write session's deadline (`views::WRITE_BUDGET`, 30 s), and a second reset changes nothing.
#[sqlx::test(migrations = false)]
async fn admin_reset_recreates_every_deleted_setup_row(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let routes = seeded_admin_rows(&h.registry, "ui-routes");
    let views = seeded_admin_rows(&h.registry, "ui-views");
    assert!(
        routes.len() > 50 && views.len() > 50,
        "{} {}",
        routes.len(),
        views.len()
    );
    h.exec("DELETE FROM ui_route WHERE tenant_id = $1 AND area = 'setup'", &h.a)
        .await;
    h.exec("DELETE FROM ui_view WHERE tenant_id = $1 AND area <> 'app'", &h.a)
        .await;

    let started = std::time::Instant::now();
    let (status, body) = h.reset(&h.a, h.a.admin, json!({"scope": "admin-ui"})).await;
    let took = started.elapsed();
    assert_eq!(status, StatusCode::CREATED, "{body}");
    // A third of the write session's 30 s budget stays free. 15 s was too tight once the seeds
    // grew: CI's loaded shard took 15.7 s, 16.3 s and 17.0 s (kn-dev #825's runs, 2026-11-24).
    assert!(took < Duration::from_secs(20), "the reset took {took:?}");
    let done = actions(&body);
    for (kind, names) in [("ui-routes", &routes), ("ui-views", &views)] {
        for name in names {
            assert!(done.contains(&one(kind, name, "created")), "{kind} {name}: {done:?}");
        }
    }
    assert_eq!(
        h.names(
            "SELECT name FROM ui_route WHERE tenant_id = $1 AND area = 'setup'",
            &h.a
        )
        .await,
        routes
    );
    assert_eq!(
        h.names("SELECT name FROM ui_view WHERE tenant_id = $1 AND area <> 'app'", &h.a)
            .await,
        views
    );

    let (status, again) = h.reset(&h.a, h.a.admin, json!({"scope": "admin-ui"})).await;
    assert_eq!(status, StatusCode::CREATED, "{again}");
    assert_eq!(again["data"]["attributes"]["changed"], json!(false), "{again}");
}

/// A reset whose write session runs out of time (another session holds the row past the
/// session's deadline) answers `503 DATABASE_BUSY` with `Retry-After`, never a `500`, and writes
/// nothing (kn-dev gate run 42942791189).
#[sqlx::test(migrations = false)]
async fn a_reset_out_of_time_is_busy(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    h.exec(EDIT_VIEW, &h.a).await;
    let mut holder = h.tdb.admin().await;
    sqlx::query("BEGIN").execute(&mut holder).await.unwrap();
    sqlx::query("SELECT 1 FROM ui_view WHERE tenant_id = $1 AND name = 'core.views' FOR UPDATE")
        .bind(h.a.uuid())
        .execute(&mut holder)
        .await
        .unwrap();
    let path = format!("/{}/api/admin/config/item-resets", h.a.slug);
    let row = json!({"data": {"type": "config-item-resets",
        "attributes": {"configType": "ui-views", "key": "core.views"}}});
    let response = h.send(Method::POST, &path, &h.a, Some(h.a.admin), Some(row)).await;
    let retry_after = response.headers().get("retry-after").cloned();
    let (status, body) = read(response).await;
    sqlx::query("ROLLBACK").execute(&mut holder).await.unwrap();
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert_eq!(body["errors"][0]["code"], json!("DATABASE_BUSY"), "{body}");
    assert!(retry_after.is_some(), "{body}");
    assert_eq!(
        h.description(&h.a, "core.views").await.as_deref(),
        Some("edited by the tenant"),
        "nothing written"
    );
}

/// R27: the reset takes the tenant fence before it reads: a metadata writer holding it commits
/// first, and the reset sees its edit.
#[sqlx::test(migrations = false)]
async fn reset_takes_the_tenant_fence(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let scope = h.scope(&h.a).await;
    let mut writer =
        h.db.begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    writer.ui_input_shared().await.unwrap();
    writer.security_metadata_exclusive(scope.id()).await.unwrap();
    sqlx::query("UPDATE ui_view SET description = 'edited by the tenant' WHERE name = 'core.views'")
        .execute(writer.conn())
        .await
        .unwrap();
    let reset = h.reset(&h.a, h.a.admin, json!({"configType": "ui-views", "key": "core.views"}));
    let commit = async {
        tokio::time::sleep(Duration::from_millis(400)).await;
        writer.commit().await.unwrap();
    };
    let ((status, body), ()) = tokio::join!(reset, commit);
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(actions(&body), [one("ui-views", "core.views", "updated")]);
    assert_eq!(h.description(&h.a, "core.views").await, h.packaged_description());
}

/// R26: a platform admin resets another tenant's `ui-*` row; any other type is not reachable,
/// and the answer says "managed by git" was ignored.
#[sqlx::test(migrations = false)]
async fn a_platform_admin_resets_another_tenant(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    h.exec(EDIT_VIEW, &h.b).await;
    let path = format!("/{}/api/admin/tenants/{}/config/item-resets", h.a.slug, h.b.uuid());
    let body = |attributes: Value| json!({"data": {"type": "config-item-resets", "attributes": attributes}});
    let row = json!({"configType": "ui-views", "key": "core.views"});
    let (status, reply) = h
        .call(Method::POST, &path, &h.a, Some(h.a.admin), Some(body(row.clone())))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{reply}");
    assert_eq!(actions(&reply), [one("ui-views", "core.views", "updated")]);
    assert_eq!(reply["meta"]["managedByGit"], json!("ignored"));
    assert_eq!(h.description(&h.b, "core.views").await, h.packaged_description());

    let profiles = json!({"configType": "profiles", "key": "System Administrator"});
    let (status, _) = h
        .call(Method::POST, &path, &h.a, Some(h.a.admin), Some(body(profiles)))
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    // Tenant b's admin holds no platform-admin grant.
    let theirs = format!("/{}/api/admin/tenants/{}/config/item-resets", h.b.slug, h.a.uuid());
    let (status, _) = h
        .call(Method::POST, &theirs, &h.b, Some(h.b.admin), Some(body(row)))
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

fn ui_reset(slug: &str, one: bool, dry_run: bool) -> crate::ui_reset::UiCommand {
    crate::ui_reset::UiCommand::Reset {
        tenant: slug.to_owned(),
        config_type: one.then(|| "ui-views".to_owned()),
        key: one.then(|| "core.views".to_owned()),
        admin_ui: !one,
        disable_colliding: false,
        dry_run,
    }
}

async fn run_ui_reset(h: &Harness, command: &crate::ui_reset::UiCommand) -> (bool, Vec<Value>) {
    let mut out = Vec::new();
    let done = crate::ui_reset::run(&h.db, command, &mut out).await.unwrap();
    let lines = String::from_utf8(out)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    (done, lines)
}

/// R22: `kn ui reset` resets one tenant with no sign-in, as `SYSTEM`, and says it ignored
/// "managed by git".
#[sqlx::test(migrations = false)]
async fn ui_reset_resets_one_tenant_with_no_sign_in(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    h.exec(EDIT_VIEW, &h.a).await;
    h.exec(EDIT_VIEW, &h.b).await;
    let (done, lines) = run_ui_reset(&h, &ui_reset(h.a.slug, true, false)).await;
    assert!(done, "{lines:?}");
    assert_eq!(lines[0]["kind"], json!("item"));
    assert_eq!(lines[0]["action"], json!("updated"));
    assert_eq!(lines[0]["naturalKey"], json!("core.views"));
    let summary = lines.last().unwrap();
    assert_eq!(summary["kind"], json!("summary"));
    assert_eq!(summary["managedByGit"], json!("ignored"));
    assert_eq!(h.description(&h.a, "core.views").await, h.packaged_description());
    assert_eq!(
        h.description(&h.b, "core.views").await.as_deref(),
        Some("edited by the tenant")
    );
    let mut admin = h.tdb.admin().await;
    let source: String = sqlx::query_scalar(
        "SELECT v.change_source FROM record_version v JOIN ui_view u ON u.tenant_id = v.tenant_id AND u.id = v.record_id \
         WHERE v.tenant_id = $1 AND u.name = 'core.views' ORDER BY v.version_number DESC LIMIT 1",
    )
    .bind(h.a.uuid())
    .fetch_one(&mut admin)
    .await
    .unwrap();
    assert_eq!(source, "SYSTEM");

    let (done, lines) = run_ui_reset(&h, &ui_reset("no-such-tenant", false, false)).await;
    assert!(!done, "{lines:?}");
}

/// R22: `--dry-run` reports and writes nothing.
#[sqlx::test(migrations = false)]
async fn ui_reset_dry_run_writes_nothing(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    h.exec(EDIT_VIEW, &h.a).await;
    let (done, lines) = run_ui_reset(&h, &ui_reset(h.a.slug, false, true)).await;
    assert!(done, "{lines:?}");
    assert!(
        lines
            .iter()
            .any(|l| l["naturalKey"] == json!("core.views") && l["action"] == json!("updated")),
        "{lines:?}"
    );
    assert_eq!(lines.last().unwrap()["dryRun"], json!(true));
    assert_eq!(
        h.description(&h.a, "core.views").await.as_deref(),
        Some("edited by the tenant")
    );
}

/// R22: the report holds no row content, neither the tenant's nor the package's.
#[sqlx::test(migrations = false)]
async fn ui_reset_prints_no_row_content(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    h.exec(
        "UPDATE ui_view SET description = 'sentinel-row-content-4141' WHERE tenant_id = $1 AND name = 'core.views'",
        &h.a,
    )
    .await;
    let mut out = Vec::new();
    assert!(
        crate::ui_reset::run(&h.db, &ui_reset(h.a.slug, false, false), &mut out)
            .await
            .unwrap()
    );
    let text = String::from_utf8(out).unwrap();
    assert!(!text.contains("sentinel-row-content-4141"), "{text}");
    if let Some(packaged) = h.packaged_description() {
        assert!(!text.contains(&packaged), "{text}");
    }
}
