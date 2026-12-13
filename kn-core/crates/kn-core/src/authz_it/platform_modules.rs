//! Kn-dev spec p5/17 C20–C23 on the core process as `serve` wires it: a distribution platform
//! module (the generic fixture `testing::platform_module`, registered by its own seeder as
//! kn-notify is) serves its routes and its package content to every tenant with no install. Its route call is native, at the address a stand-in module listens on. The bodies are
//! here; `modules_it` and `ui_manifest_it` name them as the spec's test map does.

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;

use super::*;
use crate::testing::PLATFORM_MODULE as MODULE;

/// The stand-in native module: records each request (method, path and query, headers, body) and
/// answers `{"ok": true}`.
async fn module() -> (String, Arc<Mutex<Vec<Value>>>) {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let kept = seen.clone();
    let app = axum::Router::new().fallback(
        move |method: axum::http::Method, uri: axum::http::Uri, headers: axum::http::HeaderMap, body: String| {
            let kept = kept.clone();
            async move {
                let names: serde_json::Map<String, Value> = headers
                    .iter()
                    .map(|(name, value)| (name.as_str().to_owned(), json!(value.to_str().unwrap_or_default())))
                    .collect();
                kept.lock().unwrap().push(json!({
                    "method": method.as_str(),
                    "target": uri.path_and_query().map(|p| p.as_str().to_owned()),
                    "headers": names,
                    "body": body,
                }));
                axum::Json(json!({"ok": true}))
            }
        },
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (format!("http://{addr}/modules/{MODULE}"), seen)
}

/// Both tenants on a stack where kn-notify and, when `registered`, the platform module ran their
/// migrate steps, and this process loaded the set as serve does; `native` the native addresses.
async fn harness(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
    native: core_modules::native::NativeAddresses,
    registered: bool,
) -> Harness {
    if registered {
        crate::testing::load_with_platform_module();
    } else {
        crate::testing::load_kn_notify();
    }
    // A template of its own per distribution set: never `migrated`'s (see `provisioned`).
    let sets = [crate::schema::migrations()];
    let name = format!("\nplatform_modules registered {registered}");
    let fingerprint = kn_db::testing::migrations_fingerprint(&sets, &crate::testing::template_extra(&name));
    let tdb = TestDatabase::provision_from_template(pool, connect, &fingerprint, async |tdb| {
        crate::testing::migrate(tdb).await;
    })
    .await;
    crate::testing::register_kn_notify(&tdb.db()).await;
    if registered {
        crate::testing::register_platform_module(&tdb.db()).await;
    }
    tdb.run_as_platform(
        "DELETE FROM setting_platform_value WHERE key = 'platform.public-base-url'; \
         INSERT INTO setting_platform_value (id, scope, key, value, updated_at) \
         VALUES (gen_random_uuid(), 'platform', 'platform.public-base-url', '\"https://platform.example.test\"', now())",
    )
    .await;
    provision_both(&tdb).await;
    let db = tdb.db();
    Harness::on(tdb, db, false, crate::testing::outbound(native), None).await
}

async fn with_module(pool: PgPoolOptions, connect: PgConnectOptions) -> (Harness, Arc<Mutex<Vec<Value>>>) {
    let (address, seen) = module().await;
    let native = core_modules::native::NativeAddresses::of([(MODULE, address.as_str())]).unwrap();
    (harness(pool, connect, native, true).await, seen)
}

/// A route call of `user` in `tenant` to `rest` below the module's prefix, with `headers`.
async fn route_call(
    h: &Harness,
    tenant: &T,
    user: Uuid,
    method: Method,
    rest: &str,
    headers: &[(&str, &str)],
    body: Option<&str>,
) -> (StatusCode, Value) {
    let path = format!("/{}/modules/{MODULE}{rest}", tenant.slug);
    let assertion = h.running.assertion(tenant.uuid(), Some(user), method.as_str(), &path);
    let mut request = h
        .http
        .request(method, h.running.url(&path))
        .header(kn_service::assertion::HEADER, assertion);
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    if let Some(body) = body {
        request = request.header("content-type", "application/json").body(body.to_owned());
    }
    read(request.send().await.unwrap()).await
}

/// The platform route table as kn-edge reads it.
async fn edge_routes(h: &Harness) -> Vec<Value> {
    let (status, body) = h
        .internal(Method::GET, "/internal/edge-routes", Some(TOKEN), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body["routes"]
        .as_array()
        .or_else(|| body.as_array())
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter(|route| route["owner"] == json!(format!("module:{MODULE}")))
        .collect()
}

fn claims_of(request: &Value) -> Value {
    let token = request["headers"]["authorization"]
        .as_str()
        .unwrap()
        .strip_prefix("Bearer ")
        .unwrap();
    serde_json::from_slice(&URL_SAFE_NO_PAD.decode(token.split('.').nth(1).unwrap()).unwrap()).unwrap()
}

/// C20: the module's routes are platform rows of owner `module:<id>`, and a call of either tenant's
/// admin reaches the module with that tenant, with no install in either.
pub(crate) async fn platform_module_routes_serve_every_tenant(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (h, seen) = with_module(pool, connect).await;
    let ids: Vec<Value> = edge_routes(&h).await.into_iter().map(|r| r["id"].clone()).collect();
    assert_eq!(
        ids,
        [
            json!(format!("module.{MODULE}.notes")),
            json!(format!("module.{MODULE}.reports"))
        ]
    );
    for tenant in [&h.a, &h.b] {
        let (status, body) = route_call(&h, tenant, tenant.admin, Method::GET, "/reports/today", &[], None).await;
        assert_eq!(status, StatusCode::OK, "{}: {body}", tenant.slug);
        assert_eq!(body, json!({"ok": true}));
    }
    let seen = seen.lock().unwrap().clone();
    let tenants: Vec<Value> = seen.iter().map(|r| claims_of(r)["tenant_id"].clone()).collect();
    assert_eq!(tenants, [json!(h.a.uuid().to_string()), json!(h.b.uuid().to_string())]);
    let mut admin = h.tdb.admin().await;
    let installs: i64 = sqlx::query_scalar("SELECT count(*) FROM tenant_module WHERE module_id = $1")
        .bind(MODULE)
        .fetch_one(&mut admin)
        .await
        .unwrap();
    assert_eq!(installs, 0);
    // A path no route declares is `404`, and nothing is called.
    let (status, _) = route_call(&h, &h.a, h.a.admin, Method::GET, "/other", &[], None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(seen.len(), 2);
}

/// C20 (spec p4/07 C15, p4/06 C14): the call goes to `{native address}/routes{rest}?{raw query}`,
/// signed for `kn-native://<module>` (`htu` the native base, the path and the raw query), `sub`
/// the module, the tenant's claims, `route` `{key, url}` and `caller`, no access token and no
/// `ath`; only the `required` allowlist of headers is forwarded, the body byte for byte.
pub(crate) async fn platform_module_route_call_is_native_with_its_claims(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let (h, seen) = with_module(pool, connect).await;
    let (status, body) = route_call(
        &h,
        &h.b,
        h.b.admin,
        Method::GET,
        "/reports/q1?range=7d&x=a%20b",
        &[("accept-language", "fr"), ("x-custom", "dropped"), ("cookie", "c=1")],
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = route_call(
        &h,
        &h.b,
        h.b.admin,
        Method::POST,
        "/notes",
        &[],
        Some(r#"{"text":"hi"}"#),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let seen = seen.lock().unwrap().clone();
    assert_eq!(seen.len(), 2, "{seen:?}");
    let get = &seen[0];
    assert_eq!(get["method"], json!("GET"));
    assert_eq!(
        get["target"],
        json!(format!("/modules/{MODULE}/routes/reports/q1?range=7d&x=a%20b"))
    );
    assert_eq!(get["headers"]["accept-language"], json!("fr"));
    assert_eq!(get["headers"]["x-custom"], Value::Null);
    assert_eq!(get["headers"]["cookie"], Value::Null);
    assert_eq!(get["headers"]["kn-access-token"], Value::Null);
    let claims = claims_of(get);
    assert_eq!(claims["aud"], json!(format!("kn-native://{MODULE}")), "{claims}");
    assert_eq!(claims["sub"], json!(MODULE), "{claims}");
    assert_eq!(
        claims["htu"],
        json!(format!("kn-native://{MODULE}/routes/reports/q1?range=7d&x=a%20b")),
        "{claims}"
    );
    assert_eq!(claims["tenant_id"], json!(h.b.uuid().to_string()), "{claims}");
    assert_eq!(claims["tenant_slug"], json!(h.b.slug), "{claims}");
    assert_eq!(claims["ath"], Value::Null, "{claims}");
    assert_eq!(claims["route"]["key"], json!("reports"), "{claims}");
    assert_eq!(
        claims["route"]["url"],
        json!(format!(
            "https://platform.example.test/{}/modules/{MODULE}/reports/q1?range=7d&x=a%20b",
            h.b.slug
        )),
        "{claims}"
    );
    assert_eq!(claims["caller"]["sub"], json!(h.b.admin.to_string()), "{claims}");
    let post = &seen[1];
    assert_eq!(post["target"], json!(format!("/modules/{MODULE}/routes/notes")));
    assert_eq!(post["body"], json!(r#"{"text":"hi"}"#));
    assert_eq!(claims_of(post)["route"]["key"], json!("notes"));
}

/// C20 (spec p4/06 C13 (5)): core checks the route's permission again; a member without it is
/// `403` and the module is never called.
pub(crate) async fn platform_module_route_checks_the_permission(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (h, seen) = with_module(pool, connect).await;
    let member = h.user(&h.b, "member@tenant-b.example.com", "Standard User").await;
    let (status, body) = route_call(&h, &h.b, member, Method::GET, "/reports/today", &[], None).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert!(seen.lock().unwrap().is_empty());
    // The admin's profile holds the permission the package grants (C21).
    let (status, body) = route_call(&h, &h.b, h.b.admin, Method::GET, "/reports/today", &[], None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

/// C20 (spec p4/07 C17): without the module's native address in this process the call is
/// `503 MODULE_UNAVAILABLE`, `meta.reason` `not-deployed`.
pub(crate) async fn no_native_address_is_not_deployed(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = harness(pool, connect, core_modules::native::NativeAddresses::none(), true).await;
    let (status, body) = route_call(&h, &h.a, h.a.admin, Method::GET, "/reports/today", &[], None).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert_eq!(code(&body), "MODULE_UNAVAILABLE", "{body}");
    assert_eq!(body["errors"][0]["meta"]["reason"], json!("not-deployed"), "{body}");
}

/// C23: before the module's seeder ran, its routes are in no route table and a call is `404`;
/// once its version is seeded, with its routes in the same commit, the call is served, with no
/// restart of core.
pub(crate) async fn platform_module_routes_wait_for_the_seed(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (address, seen) = module().await;
    let native = core_modules::native::NativeAddresses::of([(MODULE, address.as_str())]).unwrap();
    let h = harness(pool, connect, native, false).await;
    assert!(edge_routes(&h).await.is_empty());
    let (status, body) = route_call(&h, &h.a, h.a.admin, Method::GET, "/reports/today", &[], None).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert!(seen.lock().unwrap().is_empty());
    crate::testing::register_platform_module(&h.db).await;
    assert_eq!(edge_routes(&h).await.len(), 2);
    let mut last = Value::Null;
    for _ in 0..100 {
        let (status, body) = route_call(&h, &h.a, h.a.admin, Method::GET, "/reports/today", &[], None).await;
        if status == StatusCode::OK {
            assert_eq!(seen.lock().unwrap().len(), 1);
            return;
        }
        last = json!({"status": status.as_u16(), "body": body});
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("the seeded module's route was never served: {last}");
}

/// The `collection` rows of `tenant` whose `member` is `value`.
async fn rows(h: &Harness, tenant: &T, collection: &str, member: &str, value: &str) -> Vec<Value> {
    let path = format!("/{}/api/{collection}?filter[{member}][eq]={value}", tenant.slug);
    let (status, body) = h.get(&path, tenant, tenant.admin).await;
    assert_eq!(status, StatusCode::OK, "{collection}: {body}");
    body["data"].as_array().cloned().unwrap_or_default()
}

/// C21 (spec p4/07 C28): the package's permissions, profile grants, `ui-views`, `ui-routes`,
/// `ui-messages` and `ui-setup-categories` are in every tenant, with no install.
pub(crate) async fn package_ui_reaches_every_tenant(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (h, _) = with_module(pool, connect).await;
    let expected = [
        ("permissions", "name", crate::testing::PLATFORM_MODULE_PERMISSION),
        ("ui-views", "name", "acme-insights.overview"),
        ("ui-routes", "name", "acme-insights.overview"),
        ("ui-messages", "key", "module.acme-insights.title"),
        ("ui-setup-categories", "name", "insights"),
    ];
    for tenant in [&h.a, &h.b] {
        for (collection, member, value) in expected {
            let found = rows(&h, tenant, collection, member, value).await;
            assert_eq!(found.len(), 1, "{} {collection} {value}: {found:?}", tenant.slug);
        }
        let mut admin = h.tdb.admin().await;
        let granted: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM profile_system_permission g JOIN profile p ON p.id = g.profile_id \
             WHERE p.tenant_id = $1 AND p.name = 'System Administrator' AND g.permission_name = $2",
        )
        .bind(tenant.uuid())
        .bind(crate::testing::PLATFORM_MODULE_PERMISSION)
        .fetch_one(&mut admin)
        .await
        .unwrap();
        assert_eq!(granted, 1, "{}", tenant.slug);
    }
}

/// C22 as kn-dev spec p4/16 amends it (C12): a platform module's UI is its catalog views, so every
/// tenant's UI manifest names no module bundle, and no UI file route answers for it.
pub(crate) async fn platform_module_ships_no_ui_code(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (h, _) = with_module(pool, connect).await;
    for tenant in [&h.a, &h.b] {
        let (status, body) = h
            .get(&format!("/{}/api/ui/manifest", tenant.slug), tenant, tenant.admin)
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let relationships = &body["data"]["relationships"];
        assert!(relationships.get("moduleBundles").is_none(), "{body}");
        assert!(relationships.get("isolatedModules").is_none(), "{body}");
        let module_ui = body["included"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|r| r["type"] == json!("ui-module-bundles") || r["type"] == json!("ui-isolated-modules"));
        assert!(!module_ui, "{body}");
    }
    // The module file route is gone: a signed-in caller's request for it is not found.
    let (status, body) = h
        .get(&format!("/ui/modules/{MODULE}/0/ui-manifest.json"), &h.a, h.a.admin)
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
}

/// A published view whose one source is the module route `route` of `module`.
fn route_view(name: &str, module: &str, route: &str) -> Value {
    json!({"data": {"type": "ui-views", "attributes": {
        "name": name,
        "displayName": "Reports",
        "published": true,
        "definition": {"schemaVersion": 1, "state": {}, "actions": {},
            "sources": {"rows": {"kind": "module-route", "module": module, "route": route}},
            "nodes": [{"kind": "component", "id": "title", "type": "kn.page-header",
                "componentVersion": "1.0.0", "props": {"title": "Reports"}, "slots": {}, "events": {}}]},
    }}})
}

/// `body`'s view diagnostics: a refused view write is `422 VIEW_INVALID` whose `meta.diagnostic`
/// names the rule (kn-dev spec p2/29).
fn diagnostics(body: &Value) -> Vec<String> {
    body["errors"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|e| e["code"] == "VIEW_INVALID")
        .filter_map(|e| e["meta"]["diagnostic"].as_str().map(str::to_owned))
        .collect()
}

/// Kn-dev spec p4/16 G1: a platform module has no install row, so a view's `module-route` source
/// on its `GET` route resolves from the routes it serves every tenant, the source the manifest's
/// `moduleRoutes` lists; an unknown module, or a route a view cannot read, still refuses.
#[sqlx::test(migrations = false)]
async fn a_view_reads_a_platform_module_route(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (h, _) = with_module(pool, connect).await;
    let path = format!("/{}/api/ui-views", h.a.slug);
    let (status, body) = h
        .call(
            Method::POST,
            &path,
            &h.a,
            Some(h.a.admin),
            Some(route_view("tenant.reports", MODULE, "reports")),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    // The client's list agrees: the manifest names the same route.
    let (status, manifest) = h.get(&format!("/{}/api/ui/manifest", h.a.slug), &h.a, h.a.admin).await;
    assert_eq!(status, StatusCode::OK, "{manifest}");
    let listed = manifest["data"]["attributes"]["moduleRoutes"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert!(
        listed
            .iter()
            .any(|r| r["module"] == json!(MODULE) && r["key"] == json!("reports")),
        "{listed:?}"
    );
    for (name, module, route) in [
        ("tenant.unknown-module", "kn-nowhere", "reports"),
        ("tenant.unknown-route", MODULE, "elsewhere"),
        // `notes` takes POST only: a view reads none of it.
        ("tenant.post-only", MODULE, "notes"),
    ] {
        let (status, body) = h
            .call(
                Method::POST,
                &path,
                &h.a,
                Some(h.a.admin),
                Some(route_view(name, module, route)),
            )
            .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{name}: {body}");
        assert!(
            diagnostics(&body).iter().any(|c| c == "VIEW_SOURCE_UNRESOLVED"),
            "{name}: {body}"
        );
    }
}

/// Kn-dev spec p4/16 G1: a platform module that does not serve (here, never registered: no
/// distribution version serves every tenant) resolves no view source.
#[sqlx::test(migrations = false)]
async fn a_view_on_an_unserved_platform_module_is_refused(pool: PgPoolOptions, connect: PgConnectOptions) {
    let native = core_modules::native::NativeAddresses::of([(MODULE, "http://127.0.0.1:9/modules/x")]).unwrap();
    let h = harness(pool, connect, native, false).await;
    let path = format!("/{}/api/ui-views", h.a.slug);
    let (status, body) = h
        .call(
            Method::POST,
            &path,
            &h.a,
            Some(h.a.admin),
            Some(route_view("tenant.reports", MODULE, "reports")),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert!(
        diagnostics(&body).iter().any(|c| c == "VIEW_SOURCE_UNRESOLVED"),
        "{body}"
    );
}
