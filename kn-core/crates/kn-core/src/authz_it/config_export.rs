//! `POST /api/admin/config/exports` through the real Core router and a real PostgreSQL (spec
//! p2/20 test map R1, R2, R4, R7–R11; annex X01–X06).
use super::*;
use core_config_tree::TreeFile;
use kn_db::{ExportGuardMode, ExportWriteTarget};

fn path(tenant: &T) -> String {
    format!("/{}/api/admin/config/exports", tenant.slug)
}

fn request(attributes: Value) -> Value {
    json!({"data": {"type": "config-exports", "attributes": attributes}})
}

impl Harness {
    /// The deployment's packages: `migrate` writes `package_state` when every tenant is installed.
    async fn package_installed(&self, tenant: &T) {
        self.execute(
            "INSERT INTO package_state (id, package_key, version, package_hash, installed_at, updated_at) \
             SELECT gen_random_uuid(), package_key, version, package_hash, now(), now() FROM package_install \
             WHERE tenant_id = $1 AND $2::uuid IS NOT NULL ON CONFLICT (package_key) DO NOTHING",
            tenant.uuid(),
            tenant.uuid(),
        )
        .await;
    }

    async fn export(&self, tenant: &T, user: Uuid, attributes: Value) -> (StatusCode, Value) {
        self.call(
            Method::POST,
            &path(tenant),
            tenant,
            Some(user),
            Some(request(attributes)),
        )
        .await
    }

    async fn set_platform_limit(&self, key: &'static str, value: i64) {
        let mut admin = self.tdb.admin().await;
        sqlx::query(
            "INSERT INTO setting_platform_value (id, scope, key, value, updated_at) \
             VALUES (gen_random_uuid(), 'platform', $1, to_jsonb($2::bigint), now())",
        )
        .bind(key)
        .bind(value)
        .execute(&mut admin)
        .await
        .unwrap();
    }

    /// What only a write moves: the outboxes' sequences (a relay drains the rows, never these)
    /// and the tenants' authorization revisions.
    async fn write_marks(&self) -> Vec<Option<i64>> {
        let mut admin = self.tdb.admin().await;
        sqlx::query_scalar(
            "SELECT pg_sequence_last_value(pg_get_serial_sequence('outbox', 'seq')) UNION ALL \
             SELECT pg_sequence_last_value(pg_get_serial_sequence('platform_outbox', 'seq')) UNION ALL \
             SELECT sum(revision)::bigint FROM authz_revision",
        )
        .fetch_all(&mut admin)
        .await
        .unwrap()
    }
}

fn files(body: &Value) -> Vec<TreeFile> {
    body["data"]["attributes"]["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| TreeFile {
            path: f["path"].as_str().unwrap().to_owned(),
            content: f["content"].as_str().unwrap().to_owned(),
        })
        .collect()
}

fn verified(body: &Value) -> core_config_tree::Verified {
    let digest = body["data"]["attributes"]["digest"].as_str().unwrap();
    assert_eq!(body["data"]["id"].as_str(), Some(digest));
    core_config_tree::verify(&files(body), digest).unwrap()
}

/// R1, R4, R10, R11: a whole tree verifies, repeats byte for byte, is never cached and writes
/// nothing; only tree items are in it.
#[sqlx::test(migrations = false)]
async fn whole_export_is_complete_repeatable_and_writes_nothing(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    h.package_installed(&h.a).await;
    let (status, created) = h
        .post(
            &h.a,
            h.a.admin,
            "profiles",
            json!({"name": "Export Fixture", "description": "exported"}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let before = h.write_marks().await;
    let response = h
        .send(
            Method::POST,
            &path(&h.a),
            &h.a,
            Some(h.a.admin),
            Some(request(json!({}))),
        )
        .await;
    assert_eq!(response.headers()["cache-control"], "private, no-store");
    assert!(response.headers().get("location").is_none());
    let (status, first) = read(response).await;
    assert_eq!(status, StatusCode::OK, "{first}");
    let tree = verified(&first);
    assert!(
        tree.items
            .iter()
            .any(|i| i.kind == "profiles" && i.key == "Export Fixture")
    );
    assert!(tree.items.iter().all(|i| i.kind != "users"), "users are not config");
    let (_, second) = h.export(&h.a, h.a.admin, json!({})).await;
    assert_eq!(first, second);
    assert_eq!(h.write_marks().await, before);
}

/// R2: an explicit empty selection stays empty; unknown names refuse; a package row is no root.
#[sqlx::test(migrations = false)]
async fn selection_refuses_rather_than_widens(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    h.package_installed(&h.a).await;
    let (status, empty) = h.export(&h.a, h.a.admin, json!({"roots": []})).await;
    assert_eq!(status, StatusCode::OK, "{empty}");
    assert_eq!(files(&empty).len(), 1, "only the manifest");
    let root = |kind: &str, key: &str| json!({"roots": [{"type": kind, "key": key}]});
    let (status, _) = h.export(&h.a, h.a.admin, root("not-a-type", "x")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) = h.export(&h.a, h.a.admin, root("profiles", "no such profile")).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, body) = h
        .export(&h.a, h.a.admin, root("profiles", "System Administrator"))
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["errors"][0]["code"], "ROOT_NOT_EXPORTABLE");
    let (status, _) = h.export(&h.a, h.a.admin, json!({"excludeTypes": ["not-a-type"]})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    for attributes in [
        json!({"closure": "dependencies"}),
        json!({"surprise": true}),
        json!({"environment": "../escape"}),
    ] {
        let (status, _) = h.export(&h.a, h.a.admin, attributes).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }
}

/// R8: a caller needs the current permissions, whatever the assertion said.
#[sqlx::test(migrations = false)]
async fn only_a_current_administrator_exports(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    h.package_installed(&h.a).await;
    let member = h.user(&h.a, "member@a.example.com", "Standard User").await;
    let (status, body) = h.export(&h.a, member, json!({})).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert!(body.get("data").is_none());
    let (status, _) = h
        .call(Method::POST, &path(&h.a), &h.a, None, Some(request(json!({}))))
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

/// R1, spec p2/31 C14: `protected` and platform-exposure values are in no tree for any caller and
/// refuse no one; as a root they answer what the read API lets the caller know.
#[sqlx::test(migrations = false)]
async fn platform_managed_values_leave_the_tree(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    h.package_installed(&h.a).await;
    for tenant in [&h.a, &h.b] {
        for key in [
            "query.cascade.max-records",
            "realtime.socket.max-per-user",
            "query.page-size.default",
        ] {
            let mut admin = h.tdb.admin().await;
            sqlx::query(
                "INSERT INTO setting_value (id, tenant_id, scope, key, value, updated_at) \
                 VALUES (gen_random_uuid(), $1, 'tenant', $2, '5', now())",
            )
            .bind(tenant.uuid())
            .bind(key)
            .execute(&mut admin)
            .await
            .unwrap();
        }
    }
    let values = |body: &Value| -> Vec<String> {
        verified(body)
            .items
            .iter()
            .filter(|i| i.kind == "setting-values")
            .map(|i| i.content["key"].as_str().unwrap().to_owned())
            .collect()
    };
    for (tenant, user) in [(&h.a, h.a.admin), (&h.b, h.b.admin)] {
        let (status, body) = h.export(tenant, user, json!({})).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(values(&body), ["query.page-size.default"]);
    }
    let (_, items) = h
        .get(&config_path(&h.a, "types/setting-values/items"), &h.a, h.a.admin)
        .await;
    let key_of = |name: &str| {
        items["data"]
            .as_array()
            .unwrap()
            .iter()
            .find(|i| i["attributes"]["key"].as_str().unwrap().ends_with(name))
            .unwrap()["attributes"]["key"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let hidden = json!({"roots": [{"type": "setting-values", "key": key_of("query.cascade.max-records")}]});
    let (status, body) = h.export(&h.a, h.a.admin, hidden.clone()).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["errors"][0]["code"], "ROOT_NOT_EXPORTABLE");
    let (status, body) = h.export(&h.b, h.b.admin, hidden).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
}

/// Spec p2/23 C10, p2/22 P5: a profile value exports under its profile's name; a user value is
/// personal and never leaves through the tree.
#[sqlx::test(migrations = false)]
async fn a_profile_value_exports_and_a_user_value_does_not(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    h.package_installed(&h.a).await;
    let mut admin = h.tdb.admin().await;
    sqlx::query(
        "INSERT INTO setting_value (id, tenant_id, scope, profile_id, key, value, updated_at) \
         SELECT gen_random_uuid(), $1, 'profile', p.id, 'query.page-size.default', '5', now() \
         FROM profile p WHERE p.tenant_id = $1 AND p.name = 'System Administrator'",
    )
    .bind(h.a.uuid())
    .execute(&mut admin)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO setting_value (id, tenant_id, scope, user_id, key, value, updated_at) \
         VALUES (gen_random_uuid(), $1, 'user', $2, 'query.page-size.default', '6', now())",
    )
    .bind(h.a.uuid())
    .bind(h.a.admin)
    .execute(&mut admin)
    .await
    .unwrap();
    let (_, items) = h
        .get(&config_path(&h.a, "types/setting-values/items"), &h.a, h.a.admin)
        .await;
    let keys: Vec<&str> = items["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["attributes"]["key"].as_str().unwrap())
        .collect();
    assert_eq!(keys, ["profile:System Administrator:query.page-size.default"]);
}

/// Kn-dev spec p9/08 R7, C14: node values are the nodes' data: two nodes' values of a key beside
/// the tenant's leave no export item and no config item; the tenant value exports as before.
#[sqlx::test(migrations = false)]
async fn export_leaves_node_values_out(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    h.package_installed(&h.a).await;
    let north = h.region_node(&h.a, "North").await;
    let south = h.region_node(&h.a, "South").await;
    let route = admin_path(&h.a, "setting-values");
    let mut bodies = vec![json!({"data": {"type": "setting-values",
        "attributes": {"scope": "tenant", "key": "ui.brand.name", "value": "Acme"}}})];
    for (node, name) in [(north, "North Acme"), (south, "South Acme")] {
        bodies.push(json!({"data": {"type": "setting-values",
            "attributes": {"scope": "org-node", "key": "ui.brand.name", "value": name},
            "relationships": {"orgNodeId": {"data": {"type": "org-nodes", "id": node}}}}}));
    }
    for body in bodies {
        let (status, answer) = h.call(Method::POST, &route, &h.a, Some(h.a.admin), Some(body)).await;
        assert_eq!(status, StatusCode::CREATED, "{answer}");
    }

    let (status, body) = h.export(&h.a, h.a.admin, json!({})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let values: Vec<(String, Value)> = verified(&body)
        .items
        .iter()
        .filter(|i| i.kind == "setting-values")
        .map(|i| {
            (
                i.content["key"].as_str().unwrap().to_owned(),
                i.content["value"].clone(),
            )
        })
        .collect();
    assert_eq!(values, [("ui.brand.name".to_owned(), json!("Acme"))]);
    for node in [north, south] {
        assert!(!body.to_string().contains(&node.to_string()), "{node} is in the export");
    }
    let (status, items) = h
        .get(&config_path(&h.a, "types/setting-values/items"), &h.a, h.a.admin)
        .await;
    assert_eq!(status, StatusCode::OK, "{items}");
    let keys: Vec<&str> = items["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["attributes"]["key"].as_str().unwrap())
        .collect();
    assert_eq!(keys, ["tenant:ui.brand.name"], "{items}");
}

/// R11: a limit refuses the export and names itself; nothing is truncated.
#[sqlx::test(migrations = false)]
async fn a_limit_refuses_and_names_itself(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    h.package_installed(&h.a).await;
    h.set_platform_limit("export.max-items", 1).await;
    let (status, body) = h.export(&h.a, h.a.admin, json!({})).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert_eq!(body["errors"][0]["code"], "EXPORT_LIMIT_EXCEEDED");
    assert_eq!(body["errors"][0]["meta"]["limit"], "export.max-items");
    assert!(body.get("data").is_none());
}

/// Annex step 3: a tenant whose package differs from the deployment's is refused, not guessed.
#[sqlx::test(migrations = false)]
async fn a_mixed_package_refuses(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    h.package_installed(&h.a).await;
    h.execute(
        "UPDATE package_install SET package_hash = 'mixed' WHERE tenant_id = $1 AND $2::uuid IS NOT NULL",
        h.a.uuid(),
        h.a.uuid(),
    )
    .await;
    let (status, body) = h.export(&h.a, h.a.admin, json!({})).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
}

/// R9, X01: an export waits for a writer that holds the guard, and its first snapshot sees what
/// the writer committed, not what stood when the request began.
#[sqlx::test(migrations = false)]
async fn an_export_waits_for_a_protected_writer_and_sees_its_commit(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Arc::new(Harness::new(pool, connect).await);
    h.package_installed(&h.a).await;
    let (status, created) = h
        .post(
            &h.a,
            h.a.admin,
            "profiles",
            json!({"name": "Snapshot Fixture", "description": "old"}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let id = crate::testing::parse_any(created["data"]["id"].as_str().unwrap()).unwrap();
    let scope = h.scope(&h.a).await;
    let mut writer =
        h.db.begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    writer.export_write_guard(ExportGuardMode::RowExclusive).await.unwrap();
    sqlx::query("UPDATE profile SET description = 'new' WHERE id = $1")
        .bind(id)
        .execute(writer.conn())
        .await
        .unwrap();
    let exporter = h.clone();
    let export = tokio::spawn(async move { exporter.export(&exporter.a, exporter.a.admin, json!({})).await });
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!export.is_finished(), "the export waits for the guard");
    writer.commit().await.unwrap();
    let (status, body) = export.await.unwrap();
    assert_eq!(status, StatusCode::OK, "{body}");
    let tree = verified(&body);
    let item = tree
        .items
        .iter()
        .find(|i| i.kind == "profiles" && i.key == "Snapshot Fixture")
        .unwrap();
    assert_eq!(item.content["description"], "new");
}

/// X09: one transaction does all of it, so a pool of one is enough: no second checkout under the
/// guards.
#[sqlx::test(migrations = false)]
async fn a_pool_of_one_exports(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::with_pool_limit(pool, connect, Some(1)).await;
    h.package_installed(&h.a).await;
    let (status, body) = h.export(&h.a, h.a.admin, json!({})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    verified(&body);
}

/// X04: a metadata write through the pipeline takes its tenant's guard first, so it waits for an
/// export.
#[sqlx::test(migrations = false)]
async fn config_writes_wait_for_an_export(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Arc::new(Harness::new(pool, connect).await);
    let scope = h.scope(&h.a).await;
    let (_, authority) = h.db.security_preparation_for_testing().with_export_snapshot();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    let held = authority.begin(&scope, deadline).await.unwrap();
    let writer = h.clone();
    let write = tokio::spawn(async move {
        writer
            .post(&writer.a, writer.a.admin, "profiles", json!({"name": "Guarded"}))
            .await
    });
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!write.is_finished(), "the config write waits for the export");
    drop(held);
    let (status, body) = write.await.unwrap();
    assert_eq!(status, StatusCode::CREATED, "{body}");
}

/// X04: a tenant that exists declares its guard before the grant's metadata; a tenant provisioned
/// in the same transaction has its guard from the trigger and no export can see it yet.
#[sqlx::test(migrations = false)]
async fn grants_guard_an_existing_tenant_before_metadata(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let mut tx = h.db.begin_platform("test: grant").await.unwrap();
    let granted = grant_platform_admin(&h.emitter, &mut tx, h.b.id, h.b.admin)
        .await
        .unwrap();
    assert!(tx.has_security_metadata_guard(h.b.id));
    let scope = h.scope(&h.b).await;
    assert!(tx.has_export_write_guard(&scope));
    h.emitter.outbox().commit_platform(tx, granted.pending).await.unwrap();
}

/// X02: a platform setting value is a catalog write: it waits for an export.
#[sqlx::test(migrations = false)]
async fn the_catalog_guard_is_exclusive_with_a_platform_writer(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let mut writer = h.db.begin_platform("test: catalog").await.unwrap();
    writer
        .export_write_guards(Some(ExportGuardMode::RowExclusive), &[])
        .await
        .unwrap();
    assert!(writer.has_export_catalog_guard());
    writer.rollback().await.unwrap();
    let scope = h.scope(&h.a).await;
    let target = ExportWriteTarget::existing(scope.clone(), ExportGuardMode::RowExclusive);
    let mut writer = h.db.begin_platform("test: tenant").await.unwrap();
    writer.export_write_guards(None, &[target]).await.unwrap();
    assert!(writer.has_export_write_guard(&scope));
    writer.rollback().await.unwrap();
}

/// Kn-dev spec p9/09 R12, C12 (the test map's `config_it::node_bound_rows_leave_the_config_tree`):
/// a node-bound provider and method are their node's data: the export, the config items and the
/// plan's tree never hold them, while a tenant-wide provider stays config.
pub(crate) async fn node_bound_rows_leave_the_config_tree(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    h.package_installed(&h.a).await;
    let north = h.region_node(&h.a, "North").await;
    super::sandboxes::bound_provider(&h, &h.a, north, "node-idp").await;
    let issuer = "https://wide-idp.example.com/realm";
    super::oidc_providers::oidc_credential(&h, &h.a, "wide-client", issuer, "kn", "wideSecret1").await;
    super::oidc_providers::provider(&h, &h.a, "wide-idp", issuer, "kn", "wide-client").await;

    let (status, body) = h.export(&h.a, h.a.admin, json!({})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let names = |kind: &str| -> Vec<String> {
        verified(&body)
            .items
            .iter()
            .filter(|i| i.kind == kind)
            .map(|i| i.content["name"].as_str().unwrap_or_default().to_owned())
            .collect()
    };
    assert!(names("oidc-providers").contains(&"wide-idp".to_owned()), "{body}");
    assert!(!names("oidc-providers").contains(&"node-idp".to_owned()), "{body}");
    assert!(
        !names("auth-methods").contains(&"node-idp-sign-in".to_owned()),
        "{body}"
    );
    assert!(
        !body.to_string().contains(&north.to_string()),
        "the node is in the export"
    );
    for kind in ["oidc-providers", "auth-methods"] {
        let (status, items) = h
            .get(&config_path(&h.a, &format!("types/{kind}/items")), &h.a, h.a.admin)
            .await;
        assert_eq!(status, StatusCode::OK, "{items}");
        assert!(!items.to_string().contains("node-idp"), "{kind}: {items}");
    }
}

/// Kn-dev spec p9/09 R12 (the test map's `config_it::a_node_with_a_provider_is_not_deleted`): a
/// node a provider or method names cannot be deleted: `409 IN_USE` naming them.
pub(crate) async fn a_node_with_a_provider_is_not_deleted(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let north = h.region_node(&h.a, "North").await;
    super::sandboxes::bound_provider(&h, &h.a, north, "node-idp").await;
    let (status, body) = h.delete(&h.a, h.a.admin, "org-nodes", &north.to_string()).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["errors"][0]["code"], "IN_USE", "{body}");
    let text = body.to_string();
    assert!(
        text.contains("oidc-providers") && text.contains("auth-methods"),
        "{body}"
    );
    assert!(text.contains("/orgNodeId"), "{body}");
}

/// Kn-dev spec p9/09 R12 (the test map's `config_it::a_node_bound_name_is_unique_across_config`):
/// a provider's name is unique in the tenant across nodes: a tenant-wide row and a node-bound one
/// never share it (`409 CONFLICT` with `meta.id`).
pub(crate) async fn a_node_bound_name_is_unique_across_config(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let north = h.region_node(&h.a, "North").await;
    let south = h.region_node(&h.a, "South").await;
    super::sandboxes::bound_provider(&h, &h.a, north, "shared").await;
    let issuer = "https://shared.example.com/realm";
    super::oidc_providers::oidc_credential(&h, &h.a, "wide-client", issuer, "kn", "wideSecret1").await;
    let wide = super::oidc_providers::provider_attributes("shared", issuer, "kn", "wide-client");
    let (status, body) = h.post(&h.a, h.a.admin, "oidc-providers", wide.clone()).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["errors"][0]["code"], "CONFLICT", "{body}");
    assert!(body["errors"][0]["meta"]["id"].is_string(), "{body}");
    let mut elsewhere = wide;
    elsewhere["orgNodeId"] = json!(south);
    let (status, body) = h.post(&h.a, h.a.admin, "oidc-providers", elsewhere).await;
    assert_eq!(status, StatusCode::CONFLICT, "another node: {body}");
    let method = json!({"name": "shared-sign-in", "kind": "oidc", "provider": "shared",
        "userTypes": ["INTERNAL"], "enabled": false});
    let (status, body) = h.post(&h.a, h.a.admin, "auth-methods", method).await;
    assert_eq!(status, StatusCode::CONFLICT, "a method's name too: {body}");
}
