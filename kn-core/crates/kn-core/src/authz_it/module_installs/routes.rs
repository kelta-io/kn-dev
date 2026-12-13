//! Module routes in an install (kn-dev spec p4/06 C5, C7, C8) on a migrated database with core
//! running: the rows of `tenant_module_route`, the served set, the tenant document's
//! `moduleRoutes` and the `authz_revision` advance. The tests live here for the install fixture;
//! `crate::modules_it::routes` and `crate::edge::it` run them under the names the spec's test map
//! gives.

use super::*;

const DOCUMENT_TOKEN: &str = TOKEN;

fn routes_file(routes: Value) -> Value {
    json!({ "path": "module-routes.json", "content": json!({ "formatVersion": 1, "routes": routes }).to_string() })
}

fn plans() -> Value {
    json!({"key": "plans", "path": "/plans", "methods": ["GET"], "auth": "required", "permission": "API_ACCESS"})
}

fn hook() -> Value {
    json!({"key": "hook", "path": "/webhooks/stripe", "methods": ["POST"], "auth": "public", "maxBodyBytes": 524288})
}

fn module<'a>(id: &'a str, version: &'a str, routes: Value) -> Version<'a> {
    Version {
        id,
        version,
        files: vec![routes_file(routes)],
        permissions: json!({ "system": [], "objects": [], "fields": [] }),
    }
}

impl Fixture {
    /// The install's rows: `(route_key, definition, xmin)`, by key.
    async fn route_rows(&self, install: Uuid) -> Vec<(String, Value, String)> {
        let mut admin = self.h.tdb.admin().await;
        sqlx::query_as(
            "SELECT route_key, definition, xmin::text FROM tenant_module_route WHERE tenant_module_id = $1 \
             ORDER BY route_key COLLATE \"C\"",
        )
        .bind(install)
        .fetch_all(&mut admin)
        .await
        .unwrap()
    }

    async fn route_keys(&self, install: Uuid) -> Vec<String> {
        self.route_rows(install).await.into_iter().map(|row| row.0).collect()
    }

    async fn revision(&self) -> i64 {
        self.h
            .count("SELECT revision FROM authz_revision WHERE tenant_id = $1", &self.h.b)
            .await
    }

    /// Tenant `b`'s edge document at its durable revision.
    async fn document(&self) -> Value {
        for _ in 0..100 {
            let head = self.revision().await;
            let path = format!(
                "/internal/tenants/{}/edge-route-policies?minGeneration={head}",
                self.h.b.id
            );
            let (status, body) = self.h.internal(Method::GET, &path, Some(DOCUMENT_TOKEN), None).await;
            if status == StatusCode::OK && self.revision().await == head {
                return body;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("the tenant document never reached its head");
    }

    async fn served_ids(&self) -> Vec<String> {
        self.document().await["moduleRoutes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|route| route["id"].as_str().unwrap().to_owned())
            .collect()
    }

    /// The served set as the store reads it in a `TenantTx` of `tenant`.
    async fn served_in(&self, tenant: &T) -> Vec<Value> {
        let scope = self.h.scope(tenant).await;
        let mut tx = self
            .h
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
        let served = core_modules::routes::served(&mut tx).await.unwrap();
        tx.rollback().await.unwrap();
        served
    }

    async fn served_of(&self, module_id: &str) -> Option<core_modules::routes::Served> {
        let scope = self.h.scope(&self.h.b).await;
        let mut tx = self
            .h
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
        let served = core_modules::routes::served_of(&mut tx, module_id).await.unwrap();
        tx.rollback().await.unwrap();
        served
    }

    async fn set(&self, sql: &'static str, install: Uuid) {
        let mut admin = self.h.tdb.admin().await;
        sqlx::query(sql).bind(install).execute(&mut admin).await.unwrap();
    }
}

/// C5, C7: install and upgrade replace the install's rows with the version's derived routes,
/// uninstall deletes them; the plan lists each route for consent, an upgrade's new route widens,
/// and the apply row's `capabilities` lists `{kind: "route", key}`.
pub(crate) async fn install_upgrade_uninstall_write_the_rows(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let one = f.stored(&module("acc-routes", "1.0.0", json!([plans(), hook()]))).await;
    let (status, plan) = f.plan(&install_of(&one)).await;
    assert_eq!(status, StatusCode::OK, "{plan}");
    let attributes = &plan["data"]["attributes"];
    assert_eq!(attributes["blockers"], json!([]), "{plan}");
    let capabilities = attributes["consent"]["capabilities"].as_array().unwrap();
    assert_eq!(capabilities.len(), 2, "{plan}");
    assert_eq!(capabilities[1]["kind"], "route");
    assert_eq!(capabilities[1]["path"], "/modules/acc-routes/webhooks/stripe");
    assert_eq!(capabilities[1]["auth"], "public");
    assert_eq!(capabilities[1]["permission"], Value::Null);
    assert!(
        capabilities[1]["disclosure"]
            .as_str()
            .unwrap()
            .starts_with("Anyone can call"),
        "{plan}"
    );

    let applied = f.applied(&install_of(&one), false).await;
    assert_eq!(
        applied["data"]["attributes"]["capabilities"],
        json!([{"kind": "route", "key": "plans"}, {"kind": "route", "key": "hook"}])
    );
    let install: Uuid = applied["data"]["relationships"]["tenantModule"]["data"]["id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    f.settled(install).await;
    let rows = f.route_rows(install).await;
    assert_eq!(rows.iter().map(|r| r.0.as_str()).collect::<Vec<_>>(), ["hook", "plans"]);
    assert_eq!(
        rows[0].1,
        json!({
            "id": "module.acc-routes.hook", "owner": "module:acc-routes", "base": "root", "tenant": true,
            "path": "/modules/acc-routes/webhooks/stripe", "methods": ["POST"], "target": {"service": "kn-core"},
            "auth": "public", "kind": "http", "timeouts": {"readMs": 35000}, "maxBodyBytes": 524288,
            "forwardCredentials": false, "cors": "edge", "responseHeaders": "module",
        })
    );
    assert_eq!(rows[1].1["permission"], "API_ACCESS");
    assert_eq!(rows[1].1["auth"], "required");

    // An upgrade replaces them, and its new route and added method widen consent.
    let events = json!({"key": "events", "path": "/events", "methods": ["GET"], "auth": "required",
        "permission": "API_ACCESS", "kind": "sse"});
    let mut wider = plans();
    wider["methods"] = json!(["GET", "POST"]);
    let two = f.stored(&module("acc-routes", "1.1.0", json!([wider, events]))).await;
    let planned = upgrade_of(install, &two);
    let (status, plan) = f.plan(&planned).await;
    assert_eq!(status, StatusCode::OK, "{plan}");
    let widened: Vec<&Value> = plan["data"]["attributes"]["consent"]["widened"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|w| w["file"] == "module-routes.json")
        .collect();
    assert_eq!(widened.len(), 2, "{plan}");
    assert_eq!(
        (widened[0]["kind"].as_str(), widened[0]["pointer"].as_str()),
        (Some("capability"), Some("/routes/0"))
    );
    assert_eq!(widened[1]["pointer"], "/routes/1");
    assert_eq!(widened[1]["before"], Value::Null);
    f.applied(&planned, false).await;
    f.settled(install).await;
    let rows = f.route_rows(install).await;
    assert_eq!(
        rows.iter().map(|r| r.0.as_str()).collect::<Vec<_>>(),
        ["events", "plans"]
    );
    assert_eq!(rows[0].1["kind"], "sse");
    assert_eq!(rows[0].1["timeouts"], json!({"readMs": 35000, "idleMs": 86_400_000}));
    assert_eq!(rows[1].1["methods"], json!(["GET", "POST"]));

    // The uninstall deletes them.
    f.applied(&uninstall_of(install, false), true).await;
    assert!(f.route_rows(install).await.is_empty());
    assert_eq!(
        f.h.count("SELECT count(*) FROM tenant_module_route WHERE tenant_id = $1", &f.h.b)
            .await,
        0
    );
}

/// C5: enable, disable and a settle write nothing to the table (the same row versions stand);
/// C7's filter serves only `active` installs' routes.
pub(crate) async fn disable_and_enable_write_no_rows(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let version = f.stored(&module("acc-toggle", "1.0.0", json!([plans(), hook()]))).await;
    let (install, _) = f.install(&version).await;
    f.settled(install).await;
    let rows = f.route_rows(install).await;
    assert_eq!(rows.len(), 2);
    assert_eq!(f.served_in(&f.h.b).await.len(), 2);

    let (status, body) = f.patch_enabled(install, false, false).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    f.settled(install).await;
    assert_eq!(f.route_rows(install).await, rows, "disable rewrote a row");
    assert!(f.served_in(&f.h.b).await.is_empty());

    let (status, body) = f.patch_enabled(install, true, false).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    f.settled(install).await;
    assert_eq!(f.route_rows(install).await, rows, "enable rewrote a row");
    assert_eq!(f.served_in(&f.h.b).await.len(), 2);
}

/// C4: each apply runs kn-routes' `check_set` on the tenant's whole set in its own transaction,
/// so a set the edge would refuse cannot commit: the apply fails and nothing of it is written.
pub(crate) async fn check_set_runs_in_the_apply(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let first = f.stored(&module("acc-first", "1.0.0", json!([plans()]))).await;
    let (install, _) = f.install(&first).await;
    f.settled(install).await;
    // A row no contributor would write: a route outside its own module's prefix.
    f.set(
        "UPDATE tenant_module_route SET definition = jsonb_set(definition, '{path}', '\"/modules/acc-second/plans\"') \
         WHERE tenant_module_id = $1",
        install,
    )
    .await;
    let second = f.stored(&module("acc-second", "1.0.0", json!([hook()]))).await;
    let digest = f.digest(&install_of(&second)).await;
    let (status, body) = f.apply(&install_of(&second), &digest, false).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{body}");
    assert_eq!(
        f.h.count(
            "SELECT count(*) FROM tenant_module WHERE tenant_id = $1 AND module_id = 'acc-second'",
            &f.h.b
        )
        .await,
        0,
        "the refused apply left its install"
    );
    assert_eq!(
        f.h.count("SELECT count(*) FROM tenant_module_route WHERE tenant_id = $1", &f.h.b)
            .await,
        1
    );
    // With the set whole again, the same apply commits.
    f.set(
        "UPDATE tenant_module_route SET definition = jsonb_set(definition, '{path}', '\"/modules/acc-first/plans\"') \
         WHERE tenant_module_id = $1",
        install,
    )
    .await;
    f.applied(&install_of(&second), false).await;
}

/// C7: the table is a tenant table under the forced policy: another tenant's `TenantTx` reads
/// and writes none of a tenant's rows.
pub(crate) async fn rls_scopes_rows_to_their_tenant(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let version = f.stored(&module("acc-rls", "1.0.0", json!([plans(), hook()]))).await;
    let (install, _) = f.install(&version).await;
    f.settled(install).await;
    assert_eq!(f.served_in(&f.h.b).await.len(), 2);
    assert!(f.served_in(&f.h.a).await.is_empty());

    let scope = f.h.scope(&f.h.a).await;
    let mut tx =
        f.h.db
            .begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    assert!(core_modules::routes::all(&mut tx).await.unwrap().is_empty());
    assert!(
        core_modules::routes::served_of(&mut tx, "acc-rls")
            .await
            .unwrap()
            .is_none()
    );
    let seen: i64 = sqlx::query_scalar("SELECT count(*) FROM tenant_module_route")
        .fetch_one(tx.conn())
        .await
        .unwrap();
    assert_eq!(seen, 0);
    let deleted = sqlx::query("DELETE FROM tenant_module_route")
        .execute(tx.conn())
        .await
        .unwrap();
    assert_eq!(deleted.rows_affected(), 0);
    // A row of another tenant cannot be written from this transaction.
    let forged = sqlx::query(
        "INSERT INTO tenant_module_route (tenant_id, tenant_module_id, module_id, route_key, definition) \
         VALUES ($1, $2, 'acc-rls', 'forged', '{}')",
    )
    .bind(f.h.b.uuid())
    .bind(install)
    .execute(tx.conn())
    .await;
    assert!(forged.is_err(), "the policy's WITH CHECK refuses a foreign row");
    drop(tx);
    assert_eq!(f.route_rows(install).await.len(), 2);

    let mut admin = f.h.tdb.admin().await;
    let (enabled, forced): (bool, bool) = sqlx::query_as(
        "SELECT relrowsecurity, relforcerowsecurity FROM pg_class WHERE relname = 'tenant_module_route'",
    )
    .fetch_one(&mut admin)
    .await
    .unwrap();
    assert!(enabled && forced);
}

/// C7: the served set is the rows whose install's `status` is `active`: a `pending`, a `failed`
/// and a `disabled` install serve nothing, with their rows kept.
pub(crate) async fn served_set_is_active_installs_only(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let version = f.stored(&module("acc-served", "1.0.0", json!([plans(), hook()]))).await;
    let (install, _) = f.install(&version).await;
    let row = f.settled(install).await;
    assert_eq!(row.status, "active");
    let active = f.served_in(&f.h.b).await;
    let ids: Vec<&str> = active.iter().map(|route| route["id"].as_str().unwrap()).collect();
    assert_eq!(
        ids,
        ["module.acc-served.hook", "module.acc-served.plans"],
        "sorted by id"
    );
    let served = f.served_of("acc-served").await.unwrap();
    assert_eq!(served.install_id, install);
    assert_eq!(served.version, "1.0.0");
    assert_eq!(served.base_url.as_deref(), Some(f.base_url().as_str()));
    assert_eq!(served.principal_id, row.principal);
    let keys: Vec<&str> = served.routes.iter().map(|route| route.key.as_str()).collect();
    assert_eq!(keys, ["hook", "plans"]);
    assert_eq!(served.routes[1].route.permission.as_deref(), Some("API_ACCESS"));
    assert!(f.served_of("acc-unknown").await.is_none());

    for (status, set, reset) in [
        (
            "pending",
            "UPDATE tenant_module SET acknowledged_version = NULL WHERE id = $1",
            "UPDATE tenant_module SET acknowledged_version = version WHERE id = $1",
        ),
        (
            "failed",
            "UPDATE tenant_module SET last_error = '{\"code\": \"MODULE_NOTICE_REFUSED\"}' WHERE id = $1",
            "UPDATE tenant_module SET last_error = NULL WHERE id = $1",
        ),
        (
            "disabled",
            "UPDATE tenant_module SET enabled = false WHERE id = $1",
            "UPDATE tenant_module SET enabled = true WHERE id = $1",
        ),
    ] {
        f.set(set, install).await;
        assert_eq!(f.row(install).await.unwrap().status, status);
        assert!(f.served_in(&f.h.b).await.is_empty(), "{status}");
        assert!(f.served_of("acc-served").await.is_none(), "{status}");
        assert_eq!(f.route_keys(install).await.len(), 2, "{status}: the rows stay");
        f.set(reset, install).await;
        assert_eq!(f.served_in(&f.h.b).await, active, "{status}");
    }
    // An install with no route is served, with none.
    let bare = f
        .stored(&module_with_collection(
            "acc-bare",
            "1.0.0",
            "acc_bare_items",
            "ACC_BARE__USE",
        ))
        .await;
    let (bare_install, _) = f.install(&bare).await;
    f.settled(bare_install).await;
    assert!(f.served_of("acc-bare").await.unwrap().routes.is_empty());
}

/// C8: the tenant document's `moduleRoutes` is the served set, sorted by `id`, always present
/// (`[]` when none), and follows install, disable and enable.
pub(crate) async fn tenant_document_carries_module_routes(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    assert_eq!(f.document().await["moduleRoutes"], json!([]));
    let version = f.stored(&module("acc-doc", "1.0.0", json!([plans(), hook()]))).await;
    let (install, _) = f.install(&version).await;
    f.settled(install).await;
    let document = f.document().await;
    assert_eq!(document["moduleRoutes"], json!(f.served_in(&f.h.b).await));
    assert_eq!(f.served_ids().await, ["module.acc-doc.hook", "module.acc-doc.plans"]);
    let rows: Vec<Value> = f.route_rows(install).await.into_iter().map(|row| row.1).collect();
    assert_eq!(document["moduleRoutes"], json!(rows));
    // kn-routes' own check, as the edge runs it on the member.
    let routes: Vec<kn_routes::Route> = serde_json::from_value(document["moduleRoutes"].clone()).unwrap();
    kn_routes::module::check_document(&routes, kn_routes::ApiPrefixes::contract()).unwrap();

    // Another tenant's document carries none of them.
    let other = format!("/internal/tenants/{}/edge-route-policies?minGeneration=0", f.h.a.id);
    let (status, body) = f.h.internal(Method::GET, &other, Some(DOCUMENT_TOKEN), None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["moduleRoutes"], json!([]));

    let (status, body) = f.patch_enabled(install, false, false).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(f.served_ids().await.is_empty(), "a disabled install serves nothing");
    let (status, body) = f.patch_enabled(install, true, false).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    f.settled(install).await;
    assert_eq!(f.served_ids().await.len(), 2);
    f.applied(&uninstall_of(install, false), true).await;
    assert_eq!(f.document().await["moduleRoutes"], json!([]));
}

/// C8: `inputHash` covers `moduleRoutes`: the same grants with and without the served routes
/// hash differently, and the same served set hashes the same again.
pub(crate) async fn input_hash_covers_module_routes(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let version = f.stored(&module("acc-hash", "1.0.0", json!([plans(), hook()]))).await;
    let (install, _) = f.install(&version).await;
    f.settled(install).await;
    let active = f.document().await;
    assert_eq!(active["moduleRoutes"].as_array().unwrap().len(), 2);
    let (status, body) = f.patch_enabled(install, false, false).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    f.settled(install).await;
    let disabled = f.document().await;
    assert_eq!(disabled["moduleRoutes"], json!([]));
    assert_ne!(disabled["inputHash"], active["inputHash"]);
    assert_eq!(disabled["policies"], active["policies"], "no grant changed");
    let (status, body) = f.patch_enabled(install, true, false).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    f.settled(install).await;
    let again = f.document().await;
    assert_eq!(again["inputHash"], active["inputHash"]);
    assert!(again["generation"].as_i64() > active["generation"].as_i64());
}

/// C8: each transaction that changes the served set advances the tenant's `authz_revision`:
/// install, the settle that makes it `active`, upgrade, disable, enable and uninstall.
pub(crate) async fn served_set_changes_advance_the_authz_revision(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    // The module does not answer yet, so the install stays `pending` after its apply.
    f.module.answer(Answer {
        status: 503,
        ..Answer::ok("{}")
    });
    let version = f.stored(&module("acc-rev", "1.0.0", json!([plans()]))).await;
    let start = f.revision().await;
    let (install, _) = f.install(&version).await;
    let installed = f.revision().await;
    assert!(installed > start, "install");
    assert_eq!(f.row(install).await.unwrap().status, "pending");
    assert!(f.served_in(&f.h.b).await.is_empty());

    // The settle that changes `status` (pending to active).
    f.module.answer(Answer::ok("{}"));
    let row = f.settled(install).await;
    assert_eq!(row.status, "active");
    let acknowledged = f.revision().await;
    assert_eq!(acknowledged, installed + 1, "a settle that changes status");
    assert_eq!(f.served_ids().await, ["module.acc-rev.plans"]);

    // An upgrade whose package changes only its routes.
    let two = f.stored(&module("acc-rev", "1.1.0", json!([plans(), hook()]))).await;
    f.applied(&upgrade_of(install, &two), false).await;
    let upgraded = f.revision().await;
    assert_eq!(upgraded, acknowledged + 1, "upgrade");
    f.settled(install).await;

    let (status, body) = f.patch_enabled(install, false, false).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let disabled = f.revision().await;
    assert_eq!(disabled, upgraded + 1, "disable");
    f.settled(install).await;

    let (status, body) = f.patch_enabled(install, true, false).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let enabled = f.revision().await;
    assert_eq!(enabled, disabled + 1, "enable");
    f.settled(install).await;
    assert_eq!(
        f.revision().await,
        enabled,
        "the enabled notice's settle keeps the status"
    );

    // Enabling an install that is already active changes nothing.
    let (status, body) = f.patch_enabled(install, true, false).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(f.revision().await, enabled);

    f.applied(&uninstall_of(install, false), true).await;
    assert!(f.revision().await > enabled, "uninstall");

    // A failed install's settle changes `status` too (pending to failed). The module answers
    // late, so the apply's revision is read before the settle.
    f.module.answer(Answer {
        status: 400,
        delay: Duration::from_millis(1500),
        ..Answer::ok("{}")
    });
    let (refused, _) = f.install(&version).await;
    let before = f.revision().await;
    assert_eq!(f.row(refused).await.unwrap().status, "pending");
    let row = f.settled(refused).await;
    assert_eq!(row.status, "failed");
    assert_eq!(f.revision().await, before + 1, "a settle that fails the install");
}

/// C8: a settle that changes only `acknowledgedVersion` (an upgrade's acknowledgement: the
/// install stays `active`) advances nothing.
pub(crate) async fn a_settle_without_a_status_change_advances_nothing(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let one = f.stored(&module("acc-ack", "1.0.0", json!([plans()]))).await;
    let (install, _) = f.install(&one).await;
    f.settled(install).await;
    // Hold the `upgraded` notice back until the upgrade's revision is read.
    f.module.answer(Answer {
        status: 503,
        ..Answer::ok("{}")
    });
    let two = f.stored(&module("acc-ack", "1.1.0", json!([plans(), hook()]))).await;
    f.applied(&upgrade_of(install, &two), false).await;
    let upgraded = f.revision().await;
    let row = f.row(install).await.unwrap();
    assert_eq!(
        (row.status.as_str(), row.acknowledged.as_deref()),
        ("active", Some("1.0.0"))
    );
    f.module.answer(Answer::ok("{}"));
    let row = f.settled(install).await;
    assert_eq!(
        (row.status.as_str(), row.acknowledged.as_deref()),
        ("active", Some("1.1.0"))
    );
    assert_eq!(f.revision().await, upgraded, "an acknowledgement that keeps the status");
    assert_eq!(f.served_ids().await.len(), 2);
}
