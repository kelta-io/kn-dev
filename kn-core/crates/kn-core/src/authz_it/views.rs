//! The view runtime against a real Postgres, NATS and the core process (spec p2/29 §6, annex;
//! spec p2/41 → test map).

use super::*;

fn page(name: &str, extra: Value) -> Value {
    let mut attributes = json!({
        "name": name,
        "displayName": "Queue",
        "published": true,
        "definition": definition("Queue"),
    });
    for (key, value) in extra.as_object().unwrap() {
        attributes[key] = value.clone();
    }
    json!({"data": {"type": "ui-views", "attributes": attributes}})
}

fn definition(title: &str) -> Value {
    json!({"schemaVersion": 1, "state": {}, "sources": {}, "actions": {}, "nodes": [{
        "kind": "component", "id": "title", "type": "kn.page-header", "componentVersion": "1.0.0",
        "props": {"title": title}, "slots": {}, "events": {},
    }]})
}

impl Harness {
    async fn view(&self, tenant: &T, name: &str, extra: Value) -> Uuid {
        let path = format!("/{}/api/ui-views", tenant.slug);
        let (status, body) = self
            .call(Method::POST, &path, tenant, Some(tenant.admin), Some(page(name, extra)))
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        crate::testing::parse_any(body["data"]["id"].as_str().unwrap()).unwrap()
    }

    async fn render(&self, tenant: &T, user: Uuid, name: &str) -> (StatusCode, Value) {
        let path = format!("/{}/api/ui-views/{name}/render", tenant.slug);
        self.get(&path, tenant, user).await
    }

    async fn catalog_generation(&self, tenant: &T) -> i64 {
        let mut admin = self.tdb.admin().await;
        sqlx::query_scalar("SELECT catalog_generation FROM ui_input_tenant_head WHERE tenant_id = $1")
            .bind(tenant.uuid())
            .fetch_one(&mut admin)
            .await
            .unwrap()
    }

    /// An edit by SQL, as a superuser on the tenant's rows.
    async fn sql(&self, tenant: &T, statement: &'static str, name: &str) {
        let mut admin = self.tdb.admin().await;
        sqlx::query(statement)
            .bind(tenant.uuid())
            .bind(name)
            .execute(&mut admin)
            .await
            .unwrap();
    }
}

/// The error envelope without what differs per request.
fn masked(mut body: Value) -> Value {
    for error in body["errors"].as_array_mut().unwrap() {
        error.as_object_mut().unwrap().remove("id");
        if let Some(meta) = error.get_mut("meta").and_then(Value::as_object_mut) {
            meta.remove("requestId");
            meta.remove("path");
        }
    }
    body
}

#[sqlx::test(migrations = false)]
async fn view_render_denied_equals_missing(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let member = h.user(&h.a, "member@tenant-a.example.com", "Standard User").await;
    h.view(&h.a, "acc.open", json!({})).await;
    h.view(&h.a, "acc.draft", json!({"published": false})).await;
    h.view(&h.a, "acc.off", json!({"active": false})).await;
    h.view(&h.a, "acc.gated", json!({"requiredPermission": "MANAGE_USERS"}))
        .await;
    h.view(&h.a, "acc.setup", json!({"area": "setup"})).await;
    h.view(&h.b, "acc.foreign", json!({})).await;

    let (status, open) = h.render(&h.a, member, "acc.open").await;
    assert_eq!(status, StatusCode::OK, "{open}");
    assert_eq!(open["data"]["type"], json!("view-renders"));
    assert_eq!(open["data"]["attributes"]["definition"], definition("Queue"));
    assert_eq!(open["data"]["attributes"]["contractVersion"], json!(1));
    assert_eq!(open["data"]["meta"]["effectiveLimits"]["maxNodes"], json!(500));

    let (status, missing) = h.render(&h.a, member, "acc.missing").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(missing["errors"][0]["code"], json!("VIEW_NOT_FOUND"));
    for name in ["acc.draft", "acc.off", "acc.gated", "acc.setup", "acc.foreign"] {
        let (status, denied) = h.render(&h.a, member, name).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{name}");
        assert_eq!(
            masked(denied),
            masked(missing.clone()),
            "{name} differs from a missing view"
        );
    }
    for name in ["acc.open", "acc.gated"] {
        let path = format!("/{}/api/ui-views/{name}/render", h.a.slug);
        let response = h.send(Method::GET, &path, &h.a, Some(member), None).await;
        assert_eq!(response.headers()["cache-control"], "private, no-store", "{name}");
    }
}

#[sqlx::test(migrations = false)]
async fn a_profile_row_never_confers_a_platform_only_view_permission(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    // Tenant a's admin holds the grant; tenant b's does not.
    h.view(&h.a, "acc.platform", json!({"requiredPermission": "MANAGE_TENANTS"}))
        .await;
    h.view(&h.b, "acc.platform", json!({"requiredPermission": "MANAGE_TENANTS"}))
        .await;
    assert_eq!(h.render(&h.a, h.a.admin, "acc.platform").await.0, StatusCode::OK);
    assert_eq!(h.render(&h.b, h.b.admin, "acc.platform").await.0, StatusCode::NOT_FOUND);
}

/// Required by spec p2/41: a row changed by SQL moves no version and is still what render serves.
#[sqlx::test(migrations = false)]
async fn render_reads_the_live_row(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    h.view(&h.a, "acc.live", json!({})).await;
    let (_, before) = h.render(&h.a, h.a.admin, "acc.live").await;
    h.sql(
        &h.a,
        "UPDATE ui_view SET definition = jsonb_set(definition, '{nodes,0,props,title}', '\"Edited\"') \
         WHERE tenant_id = $1 AND name = $2",
        "acc.live",
    )
    .await;
    let (status, after) = h.render(&h.a, h.a.admin, "acc.live").await;
    assert_eq!(status, StatusCode::OK);
    let attributes = &after["data"]["attributes"];
    assert_eq!(attributes["definition"], definition("Edited"));
    assert_eq!(attributes["viewVersion"], before["data"]["attributes"]["viewVersion"]);
    assert_ne!(attributes["contentHash"], before["data"]["attributes"]["contentHash"]);
}

/// Required by spec p2/41: the setup bit comes from this tenant's rows, in the proof statement.
#[sqlx::test(migrations = false)]
async fn view_admission_setup_bit_in_one_statement(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let member = h.user(&h.a, "member@tenant-a.example.com", "Standard User").await;
    h.view(&h.a, "acc.admin", json!({"area": "setup"})).await;
    let (status, body) = h.render(&h.a, h.a.admin, "acc.admin").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["data"]["attributes"]["area"], json!("setup"));
    assert_eq!(h.render(&h.a, member, "acc.admin").await.0, StatusCode::NOT_FOUND);

    // A stored area that is not exactly `app` reads as setup and fails closed for a member.
    h.view(&h.a, "acc.other", json!({})).await;
    assert_eq!(h.render(&h.a, member, "acc.other").await.0, StatusCode::OK);
    h.sql(
        &h.a,
        "UPDATE ui_view SET area = 'APP' WHERE tenant_id = $1 AND name = $2",
        "acc.other",
    )
    .await;
    assert_eq!(h.render(&h.a, member, "acc.other").await.0, StatusCode::NOT_FOUND);

    // With every setup route disabled nobody holds setup access; the bit is live.
    h.sql(
        &h.a,
        "UPDATE ui_route SET enabled = false WHERE tenant_id = $1 AND area = 'setup' AND $2 <> ''",
        "x",
    )
    .await;
    assert_eq!(h.render(&h.a, h.a.admin, "acc.admin").await.0, StatusCode::NOT_FOUND);
}

/// Required by spec p2/29 §6. A reader that waited for a writer sees its commit: the admission
/// statement's snapshot is taken after the fence, so a revoked view is not served.
#[sqlx::test(migrations = false)]
async fn view_render_admission_snapshot_races(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    h.view(&h.a, "acc.race", json!({})).await;
    let scope = h.scope(&h.a).await;
    let mut writer =
        h.db.begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    writer.ui_input_shared().await.unwrap();
    writer.security_metadata_exclusive(scope.id()).await.unwrap();
    sqlx::query("UPDATE ui_view SET published = false WHERE name = 'acc.race'")
        .execute(writer.conn())
        .await
        .unwrap();
    let path = format!("/{}/api/ui-views/acc.race/render", h.a.slug);
    let reader = h.get(&path, &h.a, h.a.admin);
    let commit = async {
        tokio::time::sleep(Duration::from_millis(400)).await;
        writer.commit().await.unwrap();
    };
    let ((status, _), ()) = tokio::join!(reader, commit);
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "the waited reader saw the writer's commit"
    );
}

/// Spec p2/40: a render carries its links.self, and a validation of a foreign type is `409
/// TYPE_CONFLICT`, as on every create.
#[sqlx::test(migrations = false)]
async fn a_render_links_itself_and_a_foreign_validation_conflicts(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    h.view(&h.a, "acc.linked", json!({})).await;
    let (status, rendered) = h.render(&h.a, h.a.admin, "acc.linked").await;
    assert_eq!(status, StatusCode::OK, "{rendered}");
    let link = format!("/{}/api/ui-views/acc.linked/render", h.a.slug);
    assert_eq!(rendered["data"]["links"]["self"], json!(link), "{rendered}");
    let path = format!("/{}/api/ui-view-validations", h.a.slug);
    let body = json!({"data": {"type": "conformance-wrong-type", "attributes": {"definition": definition("Queue")}}});
    let (status, refused) = h.call(Method::POST, &path, &h.a, Some(h.a.admin), Some(body)).await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["errors"][0]["code"], json!("TYPE_CONFLICT"), "{refused}");
}

/// Required by spec p2/29 §6: a catalog writer and a validation cannot cross. The waited
/// validation judges against the committed catalog.
#[sqlx::test(migrations = false)]
async fn view_validate_catalog_revision_race(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let scope = h.scope(&h.a).await;
    let path = format!("/{}/api/ui-view-validations", h.a.slug);
    let body = json!({"data": {"type": "view-validations", "attributes": {"definition": definition("Queue")}}});
    let (status, first) = h
        .call(Method::POST, &path, &h.a, Some(h.a.admin), Some(body.clone()))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{first}");
    assert_eq!(first["data"]["attributes"]["valid"], json!(true));

    let before = h.catalog_generation(&h.a).await;
    let mut writer =
        h.db.begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    writer.ui_input_shared().await.unwrap();
    writer.security_metadata_exclusive(scope.id()).await.unwrap();
    // Two rows, one transaction: the head moves once.
    for placements in ["[]", "[\"route\"]"] {
        sqlx::query(
            "UPDATE component SET placements = $1::text::jsonb WHERE tenant_id = $2 AND key = 'kn.page-header'",
        )
        .bind(placements)
        .bind(h.a.uuid())
        .execute(writer.conn())
        .await
        .unwrap();
    }
    let reader = h.call(Method::POST, &path, &h.a, Some(h.a.admin), Some(body));
    let commit = async {
        tokio::time::sleep(Duration::from_millis(400)).await;
        writer.commit().await.unwrap();
    };
    let ((status, second), ()) = tokio::join!(reader, commit);
    assert_eq!(status, StatusCode::CREATED, "{second}");
    let attributes = &second["data"]["attributes"];
    assert_eq!(attributes["valid"], json!(false));
    assert_eq!(attributes["diagnostics"][0]["code"], json!("VIEW_COMPONENT_PLACEMENT"));
    assert_eq!(h.catalog_generation(&h.a).await, before + 1);
}

/// The HTTP half of `view_validate_budgets_and_pointer_corpus`: exact pointers on a save, the
/// byte limit, a tenant request lowering a bound, and the ceiling refusing one above it.
#[sqlx::test(migrations = false)]
async fn a_save_refuses_with_exact_pointers_and_tenant_limits_lower_the_bound(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let h = Harness::new(pool, connect).await;
    let path = format!("/{}/api/ui-views", h.a.slug);
    let mut bad = definition("Queue");
    bad["nodes"][0]["type"] = json!("kn.nothing");
    let (status, body) = h
        .call(
            Method::POST,
            &path,
            &h.a,
            Some(h.a.admin),
            Some(page("acc.bad", json!({"definition": bad}))),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    let error = &body["errors"][0];
    assert_eq!(error["code"], json!("VIEW_INVALID"));
    assert_eq!(error["meta"]["diagnostic"], json!("VIEW_COMPONENT_UNKNOWN"));
    assert_eq!(
        error["source"]["pointer"],
        json!("/data/attributes/definition/nodes/0/type")
    );

    let settings = format!("/{}/api/setting-values", h.a.slug);
    let request = |key: &str, value: u64| {
        json!({"data": {"type": "setting-values",
                        "attributes": {"scope": "tenant", "key": key, "value": value}}})
    };
    let (status, body) = h
        .call(
            Method::POST,
            &settings,
            &h.a,
            Some(h.a.admin),
            Some(request("ui.views.max-nodes", 501)),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "above the ceiling: {body}");
    let (status, body) = h
        .call(
            Method::POST,
            &settings,
            &h.a,
            Some(h.a.admin),
            Some(request("ui.views.max-bytes", 40)),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");

    let (status, body) = h
        .call(
            Method::POST,
            &path,
            &h.a,
            Some(h.a.admin),
            Some(page("acc.big", json!({}))),
        )
        .await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE, "{body}");
    assert_eq!(body["errors"][0]["code"], json!("VIEW_TOO_LARGE"));
}

/// A stored definition over the current limit is a `503`, not a truncated or absent view.
#[sqlx::test(migrations = false)]
async fn a_stored_definition_over_the_limit_is_unavailable(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    h.view(&h.a, "acc.big", json!({})).await;
    let settings = format!("/{}/api/setting-values", h.a.slug);
    let body = json!({"data": {"type": "setting-values",
        "attributes": {"scope": "tenant", "key": "ui.views.max-bytes", "value": 40}}});
    let (status, created) = h.call(Method::POST, &settings, &h.a, Some(h.a.admin), Some(body)).await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    assert_eq!(
        h.render(&h.a, h.a.admin, "acc.big").await.0,
        StatusCode::SERVICE_UNAVAILABLE
    );
}

/// Spec p2/29 annex §2: a denied static view target leaves the member manifest, ref and title.
#[sqlx::test(migrations = false)]
async fn the_manifest_drops_a_denied_static_view_target(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let member = h.user(&h.a, "member@tenant-a.example.com", "Standard User").await;
    h.view(&h.a, "acc.gated", json!({"requiredPermission": "MANAGE_USERS"}))
        .await;
    h.sql(
        &h.a,
        "INSERT INTO ui_route (id, tenant_id, name, path, area, chrome, target, updated_at) \
         VALUES (gen_random_uuid(), $1, 'acc.static', '/acc', 'app', 'app', \
                 jsonb_build_object('kind', 'view', 'ref', $2::text), now())",
        "acc.gated",
    )
    .await;
    let path = format!("/{}/api/ui/manifest", h.a.slug);
    let (_, admin) = h.get(&path, &h.a, h.a.admin).await;
    assert!(admin.to_string().contains("acc.static"));
    let (status, body) = h.get(&path, &h.a, member).await;
    assert_eq!(status, StatusCode::OK);
    assert!(!body.to_string().contains("acc.gated"));
    assert!(!body.to_string().contains("acc.static"));
}

#[sqlx::test(migrations = false)]
async fn the_manifest_setup_slots_require_an_admitted_route(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    h.view(&h.a, "acc.setup", json!({"area": "setup", "published": false}))
        .await;
    h.sql(
        &h.a,
        "UPDATE ui_route SET enabled = false WHERE tenant_id = $1 AND area = $2",
        "setup",
    )
    .await;
    h.sql(
        &h.a,
        "INSERT INTO ui_route (id, tenant_id, name, path, area, chrome, target, permissions, updated_at) \
         VALUES (gen_random_uuid(), $1, 'acc.setup-route', '/acc-setup', 'setup', 'setup', \
                 jsonb_build_object('kind', 'view', 'ref', $2::text), '[\"VIEW_SETUP\"]'::jsonb, now())",
        "acc.setup",
    )
    .await;
    h.sql(
        &h.a,
        "INSERT INTO ui_slot_assignment (id, tenant_id, name, slot, area, target, updated_at) \
         VALUES (gen_random_uuid(), $1, $2, 'shell.overlay', 'setup', \
                 '{\"kind\":\"component\",\"ref\":\"kn.action-button\"}'::jsonb, now())",
        "acc.setup-slot",
    )
    .await;

    let denied = h.manifest(&h.a, h.a.admin).await.to_string();
    assert!(!denied.contains("acc.setup-route") && !denied.contains("acc.setup-slot"));
    h.sql(
        &h.a,
        "UPDATE ui_view SET published = true WHERE tenant_id = $1 AND name = $2",
        "acc.setup",
    )
    .await;
    let admitted = h.manifest(&h.a, h.a.admin).await.to_string();
    assert!(admitted.contains("acc.setup-route") && admitted.contains("acc.setup-slot"));
}

/// Spec p2/41 R2: every seeded view validates on a provisioned tenant, against its real catalog,
/// routes and collections, as the builder's validation route judges it.
#[sqlx::test(migrations = false)]
async fn seeded_views_validate_on_a_tenant(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let seeded: Value =
        serde_json::from_str(include_str!("../../../../metadata/system/records/ui-views.json")).unwrap();
    let path = format!("/{}/api/ui-view-validations", h.a.slug);
    for view in seeded["records"].as_array().unwrap() {
        let body = json!({"data": {"type": "view-validations", "attributes": {
            "definition": view["definition"], "published": true, "area": view["area"],
        }}});
        let (status, answer) = h.call(Method::POST, &path, &h.a, Some(h.a.admin), Some(body)).await;
        assert_eq!(status, StatusCode::CREATED, "{}: {answer}", view["name"]);
        assert_eq!(
            answer["data"]["attributes"]["valid"],
            json!(true),
            "{}: {answer}",
            view["name"]
        );
    }
}

/// Spec p3/05 C21: the vault pages are seeded views that validate on a tenant (the credentials
/// list, and `kn.credential-editor` for a new credential and a credential's screen with its Test;
/// the platform credentials view), behind setup
/// routes: `/credentials` for `MANAGE_CREDENTIALS`, `/platform-credentials` for the platform
/// admin (`MANAGE_TENANTS`).
#[sqlx::test(migrations = false)]
async fn the_vault_views_validate(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let file = |text: &str| serde_json::from_str::<Value>(text).unwrap()["records"].clone();
    let views = file(include_str!("../../../../metadata/system/records/ui-views.json"));
    let routes = file(include_str!("../../../../metadata/system/records/ui-routes.json"));
    let components = file(include_str!("../../../../metadata/system/records/components.json"));
    let by = |list: &Value, key: &str, name: &str| -> Value {
        list.as_array()
            .unwrap()
            .iter()
            .find(|row| row[key] == json!(name))
            .unwrap_or_else(|| panic!("{name} is not seeded"))
            .clone()
    };
    let path = format!("/{}/api/ui-view-validations", h.a.slug);
    for name in [
        "core.credentials",
        "core.credentials.new",
        "core.credentials.detail",
        "core.platform-credentials",
    ] {
        let view = by(&views, "name", name);
        assert_eq!(view["area"], json!("setup"), "{name}");
        let body = json!({"data": {"type": "view-validations", "attributes": {
            "definition": view["definition"], "published": true, "area": view["area"],
        }}});
        let (status, answer) = h.call(Method::POST, &path, &h.a, Some(h.a.admin), Some(body)).await;
        assert_eq!(status, StatusCode::CREATED, "{name}: {answer}");
        assert_eq!(answer["data"]["attributes"]["valid"], json!(true), "{name}: {answer}");
        let route = by(&routes, "name", name);
        assert_eq!(route["target"]["ref"], json!(name), "{name}");
    }
    // The editor and the detail are the schema-driven editor over the tenant's credentials.
    for name in ["core.credentials.new", "core.credentials.detail"] {
        let node = &by(&views, "name", name)["definition"]["nodes"][0];
        assert_eq!(node["type"], json!("kn.credential-editor"), "{name}");
        assert_eq!(node["props"]["resource"], json!("credentials"), "{name}");
        assert_eq!(node["props"]["id"], json!({"$route": "id"}), "{name}");
    }
    let list = by(&routes, "name", "core.credentials");
    assert_eq!(list["path"], json!("/credentials"));
    assert_eq!(list["permissions"], json!(["MANAGE_CREDENTIALS"]));
    assert_eq!(list["setupCategory"], json!("administration"));
    let platform = by(&routes, "name", "core.platform-credentials");
    assert_eq!(platform["permissions"], json!(["MANAGE_TENANTS"]));
    let test = by(&components, "key", "core.credentials.test");
    assert_eq!(test["placements"], json!(["record-action"]));
    assert_eq!(test["authorPermission"], json!("MANAGE_CREDENTIALS"));
    assert_eq!(
        by(&components, "key", "kn.platform-credentials")["placements"],
        json!(["view"])
    );
    let editor = by(&components, "key", "kn.credential-editor");
    assert_eq!(editor["placements"], json!(["view"]));
    assert_eq!(
        editor["propsSchema"]["properties"]["resource"]["enum"],
        json!(["credentials", "platform-credentials"])
    );
    // The platform page is the platform admin's only.
    let manifest = format!("/{}/api/ui/manifest", h.b.slug);
    let (_, tenant_admin) = h.get(&manifest, &h.b, h.b.admin).await;
    assert!(tenant_admin.to_string().contains("core.credentials"), "{tenant_admin}");
    assert!(
        !tenant_admin.to_string().contains("core.platform-credentials"),
        "{tenant_admin}"
    );
    let (_, platform_admin) = h.get(&format!("/{}/api/ui/manifest", h.a.slug), &h.a, h.a.admin).await;
    assert!(
        platform_admin.to_string().contains("core.platform-credentials"),
        "{platform_admin}"
    );
}

/// Spec p3/15 C15: the git page is a seeded view that validates on a tenant, `kn.config-git` behind
/// the setup route `/config-git` for `CUSTOMIZE_APPLICATION`, beside the packages page.
#[sqlx::test(migrations = false)]
async fn the_config_git_view_validates(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let file = |text: &str| serde_json::from_str::<Value>(text).unwrap()["records"].clone();
    let by = |list: &Value, key: &str, name: &str| -> Value {
        list.as_array()
            .unwrap()
            .iter()
            .find(|row| row[key] == json!(name))
            .unwrap_or_else(|| panic!("{name} is not seeded"))
            .clone()
    };
    let views = file(include_str!("../../../../metadata/system/records/ui-views.json"));
    let routes = file(include_str!("../../../../metadata/system/records/ui-routes.json"));
    let components = file(include_str!("../../../../metadata/system/records/components.json"));
    let view = by(&views, "name", "core.config-git");
    assert_eq!(view["area"], json!("setup"));
    let body = json!({"data": {"type": "view-validations", "attributes": {
        "definition": view["definition"], "published": true, "area": view["area"],
    }}});
    let path = format!("/{}/api/ui-view-validations", h.a.slug);
    let (status, answer) = h.call(Method::POST, &path, &h.a, Some(h.a.admin), Some(body)).await;
    assert_eq!(status, StatusCode::CREATED, "{answer}");
    assert_eq!(answer["data"]["attributes"]["valid"], json!(true), "{answer}");
    let node = &view["definition"]["nodes"][0];
    assert_eq!(node["type"], json!("kn.config-git"));
    let route = by(&routes, "name", "core.config-git");
    assert_eq!(route["path"], json!("/config-git"));
    assert_eq!(route["target"]["ref"], json!("core.config-git"));
    assert_eq!(route["permissions"], json!(["CUSTOMIZE_APPLICATION"]));
    assert_eq!(
        route["setupCategory"],
        by(&routes, "name", "core.packages")["setupCategory"]
    );
    let component = by(&components, "key", "kn.config-git");
    assert_eq!(component["placements"], json!(["view"]));
    assert_eq!(component["bundle"], json!("setup"));
}

/// Kn-dev spec ops/ui-portability R7, R8: a raised platform value reaches the writes, which run on
/// the app's own role: that role reads none of the settings tables.
#[sqlx::test(migrations = false)]
async fn a_write_reads_the_raised_required_renderers(pool: PgPoolOptions, connect: PgConnectOptions) {
    let raised = [("ui.portability.required-renderers", r#"["web", "apple"]"#)];
    let h = Harness::with_settings(pool, connect, &raised).await;
    let post = async |collection: &str, body: Value| {
        let path = format!("/{}/api/{collection}", h.a.slug);
        h.call(Method::POST, &path, &h.a, Some(h.a.admin), Some(body)).await
    };

    // `kn.page-header` has an apple renderer; `kn.alert` has none.
    h.view(&h.a, "acc.portable", json!({})).await;
    let mut web_only = definition("Queue");
    web_only["nodes"][0]["type"] = json!("kn.alert");
    let (status, body) = post("ui-views", page("acc.web-only", json!({"definition": web_only}))).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(
        body["errors"][0]["meta"]["diagnostic"],
        json!("VIEW_RENDERER_MISSING"),
        "{body}"
    );

    let target = json!({"kind": "component", "ref": "shell.search-results"});
    let route = json!({"data": {"type": "ui-routes", "attributes": {
        "name": "acc.search", "path": "/acc-search", "area": "app", "chrome": "app", "title": "Search",
        "enabled": true, "sortOrder": 0, "target": target,
    }}});
    let (status, body) = post("ui-routes", route).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(body.to_string().contains("routeRendererMissing"), "{body}");
}
