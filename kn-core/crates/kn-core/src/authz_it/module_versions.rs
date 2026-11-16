//! Spec p4/01: the `module-versions` routes through the real Core router, PostgreSQL and NATS, with
//! a local HTTPS module host (the test-only CA, `localhost:<port>` in `net.egress.allowed-hosts`):
//! the stores (C15), the routes (C16, C18), admission (C12, C19) and the events (C20). The fetch's
//! own rules run against the same kind of server in `core_modules::fetch::tests`.

use std::collections::HashMap;

use futures::StreamExt as _;

use super::apply_prereqs::pat;
use super::*;
use crate::testing::{Served, ServedRoutes, https_routes};

const VERSIONS: &str = "module-versions";

/// The package document of module `id`.
fn package(id: &str) -> Vec<u8> {
    let manifest = json!({ "formatVersion": 1, "id": id, "settingNamespaces": [] }).to_string();
    serde_json::to_vec(&json!({ "formatVersion": 1, "files": [{ "path": "package.json", "content": manifest }] }))
        .unwrap()
}

fn manifest(id: &str, version: &str, package: &[u8], name: &str) -> Vec<u8> {
    serde_json::to_vec(&json!({
        "protocolVersion": 2,
        "id": id,
        "version": version,
        "name": name,
        "tier": "tenant",
        "package": { "path": "kn-package.json", "sha256": core_modules::sha256_hex(package) }
    }))
    .unwrap()
}

/// The module host: its routes and the paths it was asked for.
struct Host {
    port: u16,
    routes: ServedRoutes,
    asked: Arc<Mutex<Vec<String>>>,
}

impl Host {
    async fn start() -> Self {
        let routes: ServedRoutes = Arc::new(Mutex::new(HashMap::new()));
        let (port, asked) = https_routes(routes.clone()).await;
        Self { port, routes, asked }
    }

    /// Serves `id` at `version` (named `name`); its manifest's URL.
    fn serve(&self, id: &str, version: &str, name: &str) -> String {
        let package = package(id);
        let manifest = manifest(id, version, &package, name);
        let mut routes = self.routes.lock().unwrap();
        routes.insert(format!("/m/{id}/{version}/kn-module.json"), Served::json(manifest));
        routes.insert(format!("/m/{id}/{version}/kn-package.json"), Served::json(package));
        self.url(id, version)
    }

    fn url(&self, id: &str, version: &str) -> String {
        format!("https://localhost:{}/m/{id}/{version}/kn-module.json", self.port)
    }

    fn set(&self, path: &str, served: Served) {
        self.routes.lock().unwrap().insert(path.to_owned(), served);
    }

    fn asked(&self) -> usize {
        self.asked.lock().unwrap().len()
    }
}

/// A harness whose egress lets the host through, with platform `settings`.
async fn harness(pool: PgPoolOptions, connect: PgConnectOptions, host: &Host, settings: &[(&str, &str)]) -> Harness {
    let hosts = format!("[\"localhost:{}\"]", host.port);
    let mut all = vec![("net.egress.allowed-hosts", hosts.as_str())];
    all.extend_from_slice(settings);
    Harness::with_settings(pool, connect, &all).await
}

fn fetch_body(url: &str) -> Value {
    json!({ "data": { "type": VERSIONS, "attributes": { "url": url } } })
}

fn tenant_path(tenant: &T, rest: &str) -> String {
    api_path(tenant, &format!("{VERSIONS}{rest}"))
}

fn registry_path(tenant: &T, rest: &str) -> String {
    format!("/{}/api/admin/{VERSIONS}{rest}", tenant.slug)
}

/// `POST` a fetch of `url` as `tenant`'s admin.
async fn fetch(h: &Harness, tenant: &T, url: &str) -> (StatusCode, Value) {
    h.call(
        Method::POST,
        &tenant_path(tenant, ""),
        tenant,
        Some(tenant.admin),
        Some(fetch_body(url)),
    )
    .await
}

async fn fetched(h: &Harness, tenant: &T, url: &str) -> String {
    let (status, body) = fetch(h, tenant, url).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    resource_id(&body)
}

/// `(moduleId, version, source)` of a list answer.
fn rows(body: &Value) -> Vec<(String, String, String)> {
    body["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| {
            let a = &r["attributes"];
            (
                a["moduleId"].as_str().unwrap().to_owned(),
                a["version"].as_str().unwrap().to_owned(),
                a["source"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

fn row(id: &str, version: &str, source: &str) -> (String, String, String) {
    (id.to_owned(), version.to_owned(), source.to_owned())
}

/// The audit events of `tenant` of `event_type`, once `expected` arrived.
async fn audited(h: &Harness, tenant: Option<&T>, event_type: &str, expected: usize) -> Vec<Value> {
    let mut admin = h.tdb.admin().await;
    let mut details = Vec::new();
    for _ in 0..150 {
        // A tenant's events are `audit_event` rows, the platform's `platform_audit_event` rows.
        details = match tenant {
            Some(tenant) => sqlx::query_scalar(
                "SELECT details FROM audit_event WHERE tenant_id = $1 AND event_type = $2 ORDER BY occurred_at, id",
            )
            .bind(tenant.uuid()),
            None => sqlx::query_scalar(
                "SELECT details FROM platform_audit_event WHERE event_type = $1 ORDER BY occurred_at, id",
            ),
        }
        .bind(event_type)
        .fetch_all(&mut admin)
        .await
        .unwrap();
        if details.len() >= expected {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    details
}

async fn tenant_blobs(h: &Harness, tenant: &T) -> Vec<String> {
    let mut admin = h.tdb.admin().await;
    sqlx::query_scalar("SELECT sha256 FROM tenant_module_blob WHERE tenant_id = $1 ORDER BY sha256")
        .bind(tenant.uuid())
        .fetch_all(&mut admin)
        .await
        .unwrap()
}

async fn tenant_versions(h: &Harness, tenant: &T) -> i64 {
    let mut admin = h.tdb.admin().await;
    sqlx::query_scalar("SELECT count(*) FROM tenant_module_version WHERE tenant_id = $1")
        .bind(tenant.uuid())
        .fetch_one(&mut admin)
        .await
        .unwrap()
}

/// C16: a tenant's list merges its own versions with the registry's that are not withdrawn,
/// ordered by `moduleId`, then semantic version descending; a list has no `manifest`, a single
/// read has it, and `fields` asks for it.
#[sqlx::test(migrations = false)]
async fn lists_merge_and_sort_by_semver(pool: PgPoolOptions, connect: PgConnectOptions) {
    let host = Host::start().await;
    let h = harness(pool, connect, &host, &[]).await;
    for (id, version) in [("acme-a", "1.9.0"), ("acme-a", "1.10.0"), ("acme-b", "1.0.0")] {
        fetched(&h, &h.b, &host.serve(id, version, "Example")).await;
    }
    // The registry: a's admin holds the platform grant.
    let url = host.serve("acme-a", "2.0.0", "Example");
    let (status, body) = h
        .call(
            Method::POST,
            &registry_path(&h.a, ""),
            &h.a,
            Some(h.a.admin),
            Some(fetch_body(&url)),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(attributes(&body)["source"], "platform", "{body}");
    assert_eq!(attributes(&body)["origin"], "registered", "{body}");
    let registered = resource_id(&body);

    let list = tenant_path(&h.b, "?filter[moduleId]=acme-a,acme-b");
    let (status, body) = h.get(&list, &h.b, h.b.admin).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        rows(&body),
        [
            row("acme-a", "2.0.0", "platform"),
            row("acme-a", "1.10.0", "tenant"),
            row("acme-a", "1.9.0", "tenant"),
            row("acme-b", "1.0.0", "tenant"),
        ],
        "{body}"
    );
    assert!(body["data"][0]["attributes"].get("manifest").is_none(), "{body}");
    assert_eq!(body["meta"]["page"]["total"], 4, "{body}");

    // Tenant a sees the registry version only.
    let (_, body) = h
        .get(&tenant_path(&h.a, "?filter[moduleId]=acme-a,acme-b"), &h.a, h.a.admin)
        .await;
    assert_eq!(rows(&body), [row("acme-a", "2.0.0", "platform")], "{body}");

    // filter[source], sparse fields with the manifest, and the single read.
    let (_, body) = h
        .get(
            &tenant_path(
                &h.b,
                "?filter[moduleId]=acme-a&filter[source]=tenant&fields[module-versions]=version,manifest",
            ),
            &h.b,
            h.b.admin,
        )
        .await;
    let first = &body["data"][0]["attributes"];
    assert_eq!(first.as_object().unwrap().len(), 2, "{body}");
    assert_eq!(first["manifest"]["id"], "acme-a", "{body}");
    let (status, body) = h
        .get(&tenant_path(&h.b, &format!("/{registered}")), &h.b, h.b.admin)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(attributes(&body)["manifest"]["version"], "2.0.0", "{body}");

    // A withdrawn registry version leaves the tenants' lists, and stays in the registry's.
    let patch = json!({ "data": { "type": VERSIONS, "id": registered, "attributes": { "withdrawn": true } } });
    let (status, body) = h
        .call(
            Method::PATCH,
            &registry_path(&h.a, &format!("/{registered}")),
            &h.a,
            Some(h.a.admin),
            Some(patch),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (_, body) = h
        .get(&tenant_path(&h.a, "?filter[moduleId]=acme-a"), &h.a, h.a.admin)
        .await;
    assert_eq!(rows(&body), Vec::<(String, String, String)>::new(), "{body}");
    // It stays readable by id: an install that pins it still resolves.
    let (status, body) = h
        .get(&tenant_path(&h.a, &format!("/{registered}")), &h.a, h.a.admin)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(attributes(&body)["withdrawn"], true, "{body}");
    let (_, body) = h
        .get(
            &registry_path(&h.a, "?filter[withdrawn]=true&filter[moduleId]=acme-a"),
            &h.a,
            h.a.admin,
        )
        .await;
    assert_eq!(rows(&body), [row("acme-a", "2.0.0", "platform")], "{body}");
}

/// C14: the same id, version and bytes again is `200` with the stored version; other bytes are
/// `409 MODULE_VERSION_EXISTS`.
#[sqlx::test(migrations = false)]
async fn same_bytes_is_200(pool: PgPoolOptions, connect: PgConnectOptions) {
    let host = Host::start().await;
    let h = harness(pool, connect, &host, &[]).await;
    let url = host.serve("acme-a", "1.0.0", "Example");
    let first = fetched(&h, &h.b, &url).await;
    let (status, body) = fetch(&h, &h.b, &url).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(resource_id(&body), first);
    // Other bytes at the same version (another name).
    host.serve("acme-a", "1.0.0", "Changed");
    let (status, body) = fetch(&h, &h.b, &url).await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::CONFLICT, "MODULE_VERSION_EXISTS"),
        "{body}"
    );
    assert_eq!(tenant_versions(&h, &h.b).await, 1);
}

/// C11, C14, Annex B 4: any failure answers its error and stores nothing; each admitted failure
/// writes `module-version.fetch-failed`.
#[sqlx::test(migrations = false)]
async fn nothing_stored_on_any_failure(pool: PgPoolOptions, connect: PgConnectOptions) {
    let host = Host::start().await;
    let h = harness(pool, connect, &host, &[]).await;
    let url = host.serve("acme-a", "1.0.0", "Example");
    // The package is not its pin.
    host.set("/m/acme-a/1.0.0/kn-package.json", Served::json(b"{}".to_vec()));
    let (status, body) = fetch(&h, &h.b, &url).await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::UNPROCESSABLE_ENTITY, "MODULE_DIGEST_MISMATCH"),
        "{body}"
    );
    // The host answers 500.
    let broken = host.url("acme-b", "1.0.0");
    host.set(
        "/m/acme-b/1.0.0/kn-module.json",
        Served {
            status: 500,
            ..Served::json(Vec::new())
        },
    );
    let (status, body) = fetch(&h, &h.b, &broken).await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::BAD_GATEWAY, "MODULE_FETCH_FAILED"),
        "{body}"
    );
    assert_eq!(body["errors"][0]["meta"]["reason"], "STATUS", "{body}");
    // A destination the policy refuses: nothing is asked of it.
    let before = host.asked();
    let elsewhere = format!("https://localhost:{}/m/acme-c/1.0.0/kn-module.json", host.port + 1);
    let (status, body) = fetch(&h, &h.b, &elsewhere).await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::UNPROCESSABLE_ENTITY, "DESTINATION_BLOCKED"),
        "{body}"
    );
    assert_eq!(host.asked(), before);
    // A bad request is refused before admission: no audit event.
    let (status, _) = fetch(&h, &h.b, "http://localhost/kn-module.json").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    assert_eq!(tenant_versions(&h, &h.b).await, 0);
    assert!(tenant_blobs(&h, &h.b).await.is_empty());
    let failed = audited(&h, Some(&h.b), "module-version.fetch-failed", 3).await;
    assert_eq!(failed.len(), 3, "{failed:?}");
    let codes: Vec<&str> = failed.iter().map(|d| d["code"].as_str().unwrap_or_default()).collect();
    assert_eq!(
        codes,
        ["MODULE_DIGEST_MISMATCH", "MODULE_FETCH_FAILED", "DESTINATION_BLOCKED"],
        "{failed:?}"
    );
}

/// C18: the registry routes are a platform admin's on a session: core refuses a PAT and anyone
/// without the grant, as the edge's `session-only` tag does.
#[sqlx::test(migrations = false)]
async fn admin_routes_refuse_a_pat_in_core(pool: PgPoolOptions, connect: PgConnectOptions) {
    let host = Host::start().await;
    let h = harness(pool, connect, &host, &[]).await;
    let url = host.serve("acme-a", "1.0.0", "Example");
    let list = registry_path(&h.a, "");
    let (status, body) = pat(&h, Method::GET, &list, &h.a, h.a.admin, None).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert!(detail(&body).contains("signed-in session"), "{body}");
    let (status, body) = pat(&h, Method::POST, &list, &h.a, h.a.admin, Some(fetch_body(&url))).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(host.asked(), 0, "a refused registration fetches nothing");
    // b's admin holds no platform grant.
    let (status, _) = h.get(&registry_path(&h.b, ""), &h.b, h.b.admin).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    // On a session it answers.
    let (status, body) = h.get(&list, &h.a, h.a.admin).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    // A PAT may fetch into the tenant's own store (a fetch installs nothing).
    let (status, body) = pat(
        &h,
        Method::POST,
        &tenant_path(&h.b, ""),
        &h.b,
        h.b.admin,
        Some(fetch_body(&url)),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    // A user without MANAGE_MODULES may not.
    let reader = h.user(&h.b, "reader@tenant-b.example.com", "Standard User").await;
    let (status, body) = h
        .call(
            Method::POST,
            &tenant_path(&h.b, ""),
            &h.b,
            Some(reader),
            Some(fetch_body(&url)),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
}

/// The next config event of `subscriber`, within 10 s.
async fn next_event(subscriber: &mut async_nats::Subscriber) -> Value {
    let message = tokio::time::timeout(Duration::from_secs(10), subscriber.next())
        .await
        .expect("a config event within 10 s")
        .unwrap();
    serde_json::from_slice::<Value>(&message.payload).unwrap()
}

/// C20: a fetch and a delete each write their audit event and `kn.config.module-versions.changed`
/// through the outbox; a registration and a withdrawal write the platform's.
#[sqlx::test(migrations = false)]
async fn writes_audit_and_config_changed_through_the_outbox(pool: PgPoolOptions, connect: PgConnectOptions) {
    let host = Host::start().await;
    let h = harness(pool, connect, &host, &[]).await;
    let mut tenant_events = h
        .nats
        .client()
        .subscribe(format!("kn.config.module-versions.changed.{}", h.b.uuid()))
        .await
        .unwrap();
    let mut platform_events = h
        .nats
        .client()
        .subscribe("kn.config.module-versions.changed")
        .await
        .unwrap();
    let id = fetched(&h, &h.b, &host.serve("acme-a", "1.0.0", "Example")).await;
    let event = next_event(&mut tenant_events).await;
    assert_eq!(event["payload"]["recordId"], json!(id), "{event}");
    assert_eq!(event["payload"]["change"], "created", "{event}");
    let fetched_events = audited(&h, Some(&h.b), "module-version.fetched", 1).await;
    assert_eq!(fetched_events.len(), 1);
    assert_eq!(fetched_events[0]["moduleId"], "acme-a", "{fetched_events:?}");

    let (status, _) = h
        .call(
            Method::DELETE,
            &tenant_path(&h.b, &format!("/{id}")),
            &h.b,
            Some(h.b.admin),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let event = next_event(&mut tenant_events).await;
    assert_eq!(event["payload"]["change"], "deleted", "{event}");
    assert_eq!(audited(&h, Some(&h.b), "module-version.deleted", 1).await.len(), 1);

    let url = host.serve("acme-b", "1.0.0", "Example");
    let (status, body) = h
        .call(
            Method::POST,
            &registry_path(&h.a, ""),
            &h.a,
            Some(h.a.admin),
            Some(fetch_body(&url)),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let registered = resource_id(&body);
    let event = next_event(&mut platform_events).await;
    assert_eq!(event["payload"]["recordId"], json!(registered), "{event}");
    let platform = audited(&h, None, "platform-module-version.registered", 1).await;
    assert_eq!(platform.len(), 1, "{platform:?}");
}

/// C12, C19: `modules.fetch.max-per-minute` counts each tenant's admitted fetches, failed ones too;
/// past it a fetch is `429` with `Retry-After`, and another tenant is not affected.
#[sqlx::test(migrations = false)]
async fn rate_per_tenant_is_429(pool: PgPoolOptions, connect: PgConnectOptions) {
    let host = Host::start().await;
    let h = harness(pool, connect, &host, &[("modules.fetch.max-per-minute", "2")]).await;
    fetched(&h, &h.b, &host.serve("acme-a", "1.0.0", "Example")).await;
    let (status, _) = fetch(&h, &h.b, &host.url("acme-z", "1.0.0")).await;
    assert_eq!(status, StatusCode::BAD_GATEWAY, "a failed fetch counts");
    let response = h
        .send(
            Method::POST,
            &tenant_path(&h.b, ""),
            &h.b,
            Some(h.b.admin),
            Some(fetch_body(&host.serve("acme-b", "1.0.0", "Example"))),
        )
        .await;
    let retry: u32 = response.headers()["retry-after"].to_str().unwrap().parse().unwrap();
    assert!((1..=60).contains(&retry), "{retry}");
    let (status, body) = read(response).await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::TOO_MANY_REQUESTS, "MODULE_FETCH_TOO_SOON"),
        "{body}"
    );
    fetched(&h, &h.a, &host.url("acme-b", "1.0.0")).await;
}

/// C12, C16, C19: `quota.module-versions` and `modules.tenant.max-stored-bytes` are `409`.
#[sqlx::test(migrations = false)]
async fn quota_and_storage_are_409(pool: PgPoolOptions, connect: PgConnectOptions) {
    let host = Host::start().await;
    let h = harness(pool, connect, &host, &[("quota.module-versions", "1")]).await;
    fetched(&h, &h.b, &host.serve("acme-a", "1.0.0", "Example")).await;
    let (status, body) = fetch(&h, &h.b, &host.serve("acme-a", "1.1.0", "Example")).await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::CONFLICT, "QUOTA_EXCEEDED"),
        "{body}"
    );
    assert_eq!(body["errors"][0]["meta"]["quota"], "quota.module-versions", "{body}");
    assert_eq!(body["errors"][0]["meta"]["limit"], 1, "{body}");
    // C19: the quota's usage counts the tenant's own versions.
    let path = format!("/{}/api/admin/settings/quota.module-versions", h.b.slug);
    let (status, body) = h.get(&path, &h.b, h.b.admin).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["data"]["meta"]["usage"],
        json!({"counter": "count", "used": 1}),
        "{body}"
    );
    // Registry versions do not count.
    let url = host.serve("acme-r", "1.0.0", "Example");
    let (status, body) = h
        .call(
            Method::POST,
            &registry_path(&h.a, ""),
            &h.a,
            Some(h.a.admin),
            Some(fetch_body(&url)),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    fetched(&h, &h.a, &host.url("acme-a", "1.1.0")).await;
}

/// C19: the stored bytes of a tenant.
#[sqlx::test(migrations = false)]
async fn storage_full_is_409(pool: PgPoolOptions, connect: PgConnectOptions) {
    let host = Host::start().await;
    let url = host.serve("acme-a", "1.0.0", "Example");
    let one = (package("acme-a").len() + manifest("acme-a", "1.0.0", &package("acme-a"), "Example").len()) as u64;
    let limit = (one + one / 2).to_string();
    let h = harness(
        pool,
        connect,
        &host,
        &[("modules.tenant.max-stored-bytes", limit.as_str())],
    )
    .await;
    fetched(&h, &h.b, &url).await;
    // The second version shares the package blob, but its manifest passes the limit.
    let (status, body) = fetch(&h, &h.b, &host.serve("acme-a", "1.1.0", "Example Two")).await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::CONFLICT, "MODULE_STORAGE_FULL"),
        "{body}"
    );
    assert_eq!(tenant_versions(&h, &h.b).await, 1);
}

/// C12: past `modules.fetch.max-concurrent` slots a fetch is `503` with `Retry-After`.
#[sqlx::test(migrations = false)]
async fn concurrent_slots_answer_503_with_retry_after(pool: PgPoolOptions, connect: PgConnectOptions) {
    let host = Host::start().await;
    let h = harness(pool, connect, &host, &[("modules.fetch.max-concurrent", "1")]).await;
    let url = host.serve("acme-a", "1.0.0", "Example");
    let slow = host.routes.lock().unwrap()["/m/acme-a/1.0.0/kn-module.json"].clone();
    host.set(
        "/m/acme-a/1.0.0/kn-module.json",
        Served {
            delay: Duration::from_millis(1_500),
            ..slow
        },
    );
    let first = fetch(&h, &h.b, &url);
    let second = async {
        tokio::time::sleep(Duration::from_millis(500)).await;
        h.send(
            Method::POST,
            &tenant_path(&h.a, ""),
            &h.a,
            Some(h.a.admin),
            Some(fetch_body(&url)),
        )
        .await
    };
    let ((status, body), refused) = tokio::join!(first, second);
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(refused.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(refused.headers()["retry-after"], "1");
}

/// C15: each store is its own: RLS hides another tenant's versions, a tenant's request never
/// writes the registry, and a delete drops only the blobs no other version of its store holds.
#[sqlx::test(migrations = false)]
async fn rls_hides_other_tenants(pool: PgPoolOptions, connect: PgConnectOptions) {
    let host = Host::start().await;
    let h = harness(pool, connect, &host, &[]).await;
    let id = fetched(&h, &h.b, &host.serve("acme-a", "1.0.0", "Example")).await;
    let (status, _) = h.get(&tenant_path(&h.a, &format!("/{id}")), &h.a, h.a.admin).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = h
        .call(
            Method::DELETE,
            &tenant_path(&h.a, &format!("/{id}")),
            &h.a,
            Some(h.a.admin),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    // In a's TenantTx, b's rows are not there.
    let scope = h.scope(&h.a).await;
    let mut tx = h.db.begin_tenant(&scope).await.unwrap();
    let seen: i64 = sqlx::query_scalar("SELECT count(*) FROM tenant_module_version")
        .fetch_one(tx.conn())
        .await
        .unwrap();
    let blobs: i64 = sqlx::query_scalar("SELECT count(*) FROM tenant_module_blob")
        .fetch_one(tx.conn())
        .await
        .unwrap();
    assert_eq!((seen, blobs), (0, 0));
    tx.rollback().await.unwrap();
    // A tenant's registry delete is no route: the registry's version is read-only to a tenant.
    let url = host.serve("acme-r", "1.0.0", "Example");
    let (_, body) = h
        .call(
            Method::POST,
            &registry_path(&h.a, ""),
            &h.a,
            Some(h.a.admin),
            Some(fetch_body(&url)),
        )
        .await;
    let registered = resource_id(&body);
    let (status, body) = h
        .call(
            Method::DELETE,
            &tenant_path(&h.b, &format!("/{registered}")),
            &h.b,
            Some(h.b.admin),
            None,
        )
        .await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::CONFLICT, "MODULE_VERSION_READ_ONLY"),
        "{body}"
    );
}

/// C15: the registry's tables take no write from a `TenantTx`.
#[sqlx::test(migrations = false)]
async fn platform_rows_never_written_from_a_tenant_tx(pool: PgPoolOptions, connect: PgConnectOptions) {
    let host = Host::start().await;
    let h = harness(pool, connect, &host, &[]).await;
    let scope = h.scope(&h.b).await;
    for sql in [
        "INSERT INTO module_blob (sha256, content, bytes) VALUES (repeat('a', 64), '\\x00', 1)",
        "UPDATE module_version SET withdrawn = true",
        "DELETE FROM module_version",
    ] {
        let mut tx = h.db.begin_tenant(&scope).await.unwrap();
        let result = sqlx::query(sql).execute(tx.conn()).await;
        match result {
            Err(error) => assert_eq!(crate::testing::sqlstate(&error), "42501", "{sql}: {error}"),
            Ok(done) => assert_eq!(done.rows_affected(), 0, "{sql}"),
        }
        tx.rollback().await.unwrap();
    }
    // A tenant row needs the tenant: written without the TenantTx's tenant it is refused.
    let mut tx = h.db.begin_tenant(&scope).await.unwrap();
    let error = sqlx::query(
        "INSERT INTO tenant_module_blob (tenant_id, sha256, content, bytes) VALUES ($1, repeat('b', 64), '\\x00', 1)",
    )
    .bind(h.a.uuid())
    .execute(tx.conn())
    .await
    .unwrap_err();
    assert_eq!(crate::testing::sqlstate(&error), "42501", "{error}");
    tx.rollback().await.unwrap();
}

/// C15: a tenant's own versions are reachable only in its `TenantTx`. The app role with no tenant
/// set (outside a `TenantTx`) sees none of them and writes none; the tenant's own `TenantTx` sees
/// its row. (A `PlatformTx` is `kn_platform`, which bypasses RLS by design: rule 4 keeps the
/// tenant store's functions on `TenantTx`.)
#[sqlx::test(migrations = false)]
async fn tenant_rows_need_a_tenant_tx(pool: PgPoolOptions, connect: PgConnectOptions) {
    let host = Host::start().await;
    let h = harness(pool, connect, &host, &[]).await;
    fetched(&h, &h.a, &host.serve("acme-a", "1.0.0", "Example")).await;
    assert_eq!(tenant_versions(&h, &h.a).await, 1);
    let mut app = h.tdb.app_connection().await;
    for sql in [
        "SELECT count(*) FROM tenant_module_version",
        "SELECT count(*) FROM tenant_module_version_file",
        "SELECT count(*) FROM tenant_module_blob",
    ] {
        let seen: i64 = sqlx::query_scalar(sql).fetch_one(&mut app).await.unwrap();
        assert_eq!(seen, 0, "{sql}");
    }
    let error = sqlx::query(
        "INSERT INTO tenant_module_blob (tenant_id, sha256, content, bytes) VALUES ($1, repeat('c', 64), '\\x00', 1)",
    )
    .bind(h.a.uuid())
    .execute(&mut app)
    .await
    .unwrap_err();
    assert_eq!(crate::testing::sqlstate(&error), "42501", "{error}");
    let scope = h.scope(&h.a).await;
    let mut tx = h.db.begin_tenant(&scope).await.unwrap();
    let seen: i64 = sqlx::query_scalar("SELECT count(*) FROM tenant_module_version")
        .fetch_one(tx.conn())
        .await
        .unwrap();
    assert_eq!(seen, 1, "the tenant's own TenantTx sees its version");
    tx.rollback().await.unwrap();
}

/// C15: a delete drops the version's blobs that no other version of its store references.
#[sqlx::test(migrations = false)]
async fn delete_drops_unreferenced_blobs_only(pool: PgPoolOptions, connect: PgConnectOptions) {
    let host = Host::start().await;
    let h = harness(pool, connect, &host, &[]).await;
    // Two versions of one module share the package document's bytes.
    let one = fetched(&h, &h.b, &host.serve("acme-a", "1.0.0", "Example")).await;
    let two = fetched(&h, &h.b, &host.serve("acme-a", "1.1.0", "Example")).await;
    // Tenant a holds the same bytes in its own store.
    fetched(&h, &h.a, &host.url("acme-a", "1.0.0")).await;
    let shared = core_modules::sha256_hex(&package("acme-a"));
    assert_eq!(tenant_blobs(&h, &h.b).await.len(), 3);
    let (status, _) = h
        .call(
            Method::DELETE,
            &tenant_path(&h.b, &format!("/{one}")),
            &h.b,
            Some(h.b.admin),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let left = tenant_blobs(&h, &h.b).await;
    assert_eq!(left.len(), 2, "{left:?}");
    assert!(left.contains(&shared));
    let (status, _) = h
        .call(
            Method::DELETE,
            &tenant_path(&h.b, &format!("/{two}")),
            &h.b,
            Some(h.b.admin),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert!(tenant_blobs(&h, &h.b).await.is_empty());
    assert_eq!(tenant_blobs(&h, &h.a).await.len(), 2, "another tenant's blobs stay");
}

/// Kn-dev spec p4/08 C2: registering a version with a `ui` answers `meta.disclosure`, the text an
/// operator reads before a module's code runs same-origin; one without a `ui` has none.
#[sqlx::test(migrations = false)]
async fn registering_a_ui_version_answers_the_disclosure(pool: PgPoolOptions, connect: PgConnectOptions) {
    let host = Host::start().await;
    let h = harness(pool, connect, &host, &[]).await;
    let register = |url: String| {
        let h = &h;
        async move {
            let (status, body) = h
                .call(
                    Method::POST,
                    &registry_path(&h.a, ""),
                    &h.a,
                    Some(h.a.admin),
                    Some(fetch_body(&url)),
                )
                .await;
            assert_eq!(status, StatusCode::CREATED, "{body}");
            body
        }
    };
    let plain = register(host.serve("acme-a", "1.0.0", "Example")).await;
    assert!(
        plain.get("meta").is_none_or(|meta| meta.get("disclosure").is_none()),
        "{plain}"
    );

    // The same module with a UI bundle of one block.
    let asset = b"export function Card() { return null; }".to_vec();
    let sri = format!(
        "sha256-{}",
        base64::Engine::encode(
            &base64::engine::general_purpose::STANDARD,
            <sha2::Sha256 as sha2::Digest>::digest(&asset)
        )
    );
    let ui = serde_json::to_vec(&json!({
        "name": "acme-a", "version": "1.1.0", "shared": {},
        "exposes": {"acme-a.card": {"kind": "block", "file": "assets/card.js", "export": "Card", "imports": []}},
        "files": {"assets/card.js": sri},
    }))
    .unwrap();
    let package = package("acme-a");
    let mut manifest: Value = serde_json::from_slice(&manifest("acme-a", "1.1.0", &package, "Example")).unwrap();
    manifest["ui"] = json!({ "manifest": { "path": "ui/ui-manifest.json", "sha256": core_modules::sha256_hex(&ui) } });
    let prefix = "/m/acme-a/1.1.0";
    host.set(
        &format!("{prefix}/kn-module.json"),
        Served::json(serde_json::to_vec(&manifest).unwrap()),
    );
    host.set(&format!("{prefix}/kn-package.json"), Served::json(package));
    host.set(&format!("{prefix}/ui/ui-manifest.json"), Served::json(ui));
    host.set(&format!("{prefix}/ui/assets/card.js"), Served::json(asset));
    let body = register(host.url("acme-a", "1.1.0")).await;
    assert_eq!(body["meta"]["disclosure"], core_modules::plan::UI_DISCLOSURE, "{body}");
}

/// Kn-dev spec p4/13 C8: the registry refuses to register an id the seed holds or ever held,
/// withdrawn or not (`422 MODULE_ID_RESERVED`, `meta.id`), though a `kn-` id the seed never held
/// registers as any other.
#[sqlx::test(migrations = false)]
async fn registering_a_seed_id_is_reserved(pool: PgPoolOptions, connect: PgConnectOptions) {
    let host = Host::start().await;
    let h = harness(pool, connect, &host, &[]).await;
    let register = |url: String| {
        let h = &h;
        async move {
            h.call(
                Method::POST,
                &registry_path(&h.a, ""),
                &h.a,
                Some(h.a.admin),
                Some(fetch_body(&url)),
            )
            .await
        }
    };
    // A `kn-` id the seed never held registers.
    let (status, body) = register(host.serve("kn-seeded", "1.0.0", "Example")).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    // The seed comes to hold it (a distribution version, here by the row's origin).
    let mut admin = h.tdb.admin().await;
    sqlx::query("UPDATE module_version SET origin = 'distribution', url = NULL WHERE module_id = 'kn-seeded'")
        .execute(&mut admin)
        .await
        .unwrap();
    for withdrawn in [false, true] {
        sqlx::query("UPDATE module_version SET withdrawn = $1 WHERE module_id = 'kn-seeded'")
            .bind(withdrawn)
            .execute(&mut admin)
            .await
            .unwrap();
        let (status, body) = register(host.serve("kn-seeded", "2.0.0", "Example")).await;
        assert_eq!(
            status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "withdrawn {withdrawn}: {body}"
        );
        assert_eq!(body["errors"][0]["code"], "MODULE_ID_RESERVED");
        assert_eq!(body["errors"][0]["meta"]["id"], "kn-seeded");
        assert_eq!(body["errors"][0]["meta"]["pointer"], "/id");
    }
    // Another registered id is untouched by the rule.
    let (status, body) = register(host.serve("kn-other", "1.0.0", "Example")).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}
