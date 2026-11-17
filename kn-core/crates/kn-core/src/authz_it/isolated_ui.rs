//! Kn-dev spec p4/14 (isolated module UI) on the core process as `serve` wires it: tenant `b`
//! stores and installs a tenant version with a UI bundle (spec p4/08's [`UiVersion`] on spec
//! p4/03's install fixture), with isolated UI on (`edge.isolated-ui.origin` set; kn-edge's seeded
//! `edge.response-headers` has the `isolated-ui` profile). The file route `core.ui.isolated` and
//! its index (C4, C7), and the manifest's `manifest.changed` on an origin change (C9). What a
//! browser sees is in kn-dev's `acceptance/modules/`.

use super::module_installs::Fixture;
use super::module_ui::{UiVersion, next_within, replica, socket};
use super::*;
use crate::testing::Running;

const MODULE: &str = "acc-iso";
const CHART: &str = "acc-iso.chart";
const ORIGIN: &str = "https://kelta-modules.example";
const ORIGIN_SETTING: &str = "edge.isolated-ui.origin";

/// The platform values that turn isolated UI on.
fn on() -> [(&'static str, String); 1] {
    [(ORIGIN_SETTING, format!("\"{ORIGIN}\""))]
}

/// [`on`] as the fixture takes it.
fn settings<'a>(on: &'a [(&'static str, String); 1]) -> Vec<(&'static str, &'a str)> {
    on.iter().map(|(k, v)| (*k, v.as_str())).collect()
}

/// Tenant b's stored tenant version of `acc-iso` exposing `blocks`; `(its id, the UI sha256)`.
async fn stored(f: &Fixture, version: &'static str, blocks: &[&'static str]) -> (String, String) {
    let mut ui = UiVersion::new(version, blocks);
    ui.module = MODULE;
    let (url, ui_sha256) = ui.serve(f);
    let body = json!({ "data": { "type": "module-versions", "attributes": { "url": url } } });
    let (status, body) =
        f.h.call(
            Method::POST,
            &api_path(&f.h.b, "module-versions"),
            &f.h.b,
            Some(f.h.b.admin),
            Some(body),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["data"]["attributes"]["source"], "tenant", "{body}");
    (resource_id(&body), ui_sha256)
}

/// Stores and installs a tenant version; `(the install, the UI sha256)`.
async fn installed(f: &Fixture) -> (Uuid, String) {
    let (id, ui_sha256) = stored(f, "1.0.0", &[CHART]).await;
    let (install, _) = f.install(&id).await;
    assert_eq!(f.settled(install).await.status, "active");
    (install, ui_sha256)
}

fn frame_path(slug: &str, ui_sha256: &str) -> String {
    format!("/{slug}/module-ui/{MODULE}/{ui_sha256}/frames/{CHART}.html")
}

/// A `GET` of `path` on `running` as the edge forwards it: an assertion naming `tenant`, no user.
async fn get(h: &Harness, running: &Running, tenant: &T, path: &str) -> reqwest::Response {
    h.http
        .get(running.url(path))
        .header(
            kn_service::assertion::HEADER,
            running.assertion(tenant.uuid(), None, "GET", path),
        )
        .send()
        .await
        .unwrap()
}

/// Waits up to 10 s for `path` of `tenant` on `running` to answer `expected`.
async fn becomes(h: &Harness, running: &Running, tenant: &T, path: &str, expected: StatusCode) {
    let mut status = get(h, running, tenant, path).await.status();
    for _ in 0..100 {
        if status == expected {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
        status = get(h, running, tenant, path).await.status();
    }
    assert_eq!(status, expected, "{path}");
}

/// C7, rule 4: the index reads each tenant in its own `TenantTx`: tenant b's runnable install is
/// in b's entry and in no other, and the route serves it only to b.
#[sqlx::test(migrations = false)]
async fn the_index_loads_one_tenant_tx_per_tenant(pool: PgPoolOptions, connect: PgConnectOptions) {
    let on = on();
    let f = Fixture::new(pool, connect, &settings(&on)).await;
    let (install, ui_sha256) = installed(&f).await;
    let tenants = core_tenancy::TenantRegistry::new(f.h.db.clone());
    tenants.load().await.unwrap();
    let store = core_modules::isolated_ui::PgIsolatedStore::new(
        f.h.db.clone(),
        Arc::new(core_modules::store::PgBlobs),
        tenants,
    );
    use core_modules::isolated_ui::IsolatedStore as _;
    assert!(store.ready());
    let (slug, ours) = store.load(f.h.b.id).await.unwrap().unwrap();
    assert_eq!(slug, f.h.b.slug);
    assert_eq!(ours.len(), 1, "{ours:?}");
    assert_eq!(ours[0].install_id, install);
    assert_eq!(ours[0].module_id, MODULE);
    assert_eq!(ours[0].ui_sha256, ui_sha256);
    let (_, theirs) = store.load(f.h.a.id).await.unwrap().unwrap();
    assert!(theirs.is_empty(), "{theirs:?}");
    // The route: b's frame for b, nothing for a at its own slug.
    let path = frame_path(f.h.b.slug, &ui_sha256);
    becomes(&f.h, &f.h.running, &f.h.b, &path, StatusCode::OK).await;
    let response = get(&f.h, &f.h.running, &f.h.b, &path).await;
    assert_eq!(response.headers()["content-type"], "text/html; charset=utf-8");
    assert_eq!(response.headers()["cache-control"], "no-cache");
    assert_eq!(response.headers()["access-control-allow-origin"], "*");
    assert!(response.headers().contains_key("kn-script-hashes"));
    let response = get(&f.h, &f.h.running, &f.h.a, &frame_path(f.h.a.slug, &ui_sha256)).await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    // b's path asked as tenant a: the slug is not the asserted tenant's.
    assert_eq!(
        get(&f.h, &f.h.running, &f.h.a, &path).await.status(),
        StatusCode::NOT_FOUND
    );
    // No assertion at all: nothing.
    let response = f.h.http.get(f.h.running.url(&path)).send().await.unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
}

/// Tenant `tenant`'s `kn.config.tenant-modules.changed` events in `KN_CONFIG` so far.
async fn tenant_modules_events(h: &Harness, tenant: &T) -> u64 {
    use futures::TryStreamExt as _;
    let subject = kn_nats::config::subject("tenant-modules", Some(tenant.id));
    let stream = h
        .nats
        .jetstream()
        .get_stream(kn_nats::streams::KN_CONFIG.name)
        .await
        .unwrap();
    let subjects: Vec<(String, usize)> = stream
        .info_with_subjects(&subject)
        .await
        .unwrap()
        .try_collect()
        .await
        .unwrap();
    subjects.iter().map(|(_, count)| *count as u64).sum()
}

/// Waits (10 s at most) until no `tenant-modules` event of tenant b is in the outbox and
/// `running`'s index has finished one change delivery for each event published since `before`
/// (its count was `applied` then).
async fn caught_up(h: &Harness, running: &Running, before: u64, applied: u64) {
    let mut admin = h.tdb.admin().await;
    for _ in 0..100 {
        let queued: i64 =
            sqlx::query_scalar("SELECT count(*) FROM outbox WHERE kind LIKE 'kn.config.tenant-modules.%'")
                .fetch_one(&mut admin)
                .await
                .unwrap();
        let published = tenant_modules_events(h, &h.b).await - before;
        if queued == 0 && running.isolated_ui.changes_applied() - applied >= published {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("the index never caught up with the tenant-modules events");
}

/// C7, rule 3: a second process's index changes only on `kn.config.tenant-modules.changed`: an
/// install reaches it, a direct row change alone does not, a disable through the route does.
#[sqlx::test(migrations = false)]
async fn the_index_changes_only_on_the_tenant_modules_event(pool: PgPoolOptions, connect: PgConnectOptions) {
    let on = on();
    let f = Fixture::new(pool, connect, &settings(&on)).await;
    let second = replica(&f.h).await;
    second.wait_ready().await;
    let before = tenant_modules_events(&f.h, &f.h.b).await;
    let applied = second.isolated_ui.changes_applied();
    let (install, ui_sha256) = installed(&f).await;
    let path = frame_path(f.h.b.slug, &ui_sha256);
    becomes(&f.h, &second, &f.h.b, &path, StatusCode::OK).await;
    // The install's events trail it (the lifecycle notice's settle sends one more): the second
    // process applies every one before the row changes behind its back, or a late one would
    // re-read the changed row.
    caught_up(&f.h, &second, before, applied).await;

    // A direct status change, with no event: the second process still serves it.
    let mut admin = f.h.tdb.admin().await;
    sqlx::query("UPDATE tenant_module SET enabled = false WHERE id = $1")
        .bind(install)
        .execute(&mut admin)
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(get(&f.h, &second, &f.h.b, &path).await.status(), StatusCode::OK);
    sqlx::query("UPDATE tenant_module SET enabled = true WHERE id = $1")
        .bind(install)
        .execute(&mut admin)
        .await
        .unwrap();

    // A disable through the route commits the event: both processes stop serving it.
    let (status, body) = f.patch_enabled(install, false, false).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    f.settled(install).await;
    becomes(&f.h, &second, &f.h.b, &path, StatusCode::NOT_FOUND).await;
    becomes(&f.h, &f.h.running, &f.h.b, &path, StatusCode::NOT_FOUND).await;
    assert_eq!(second.stop().await, kn_service::Exit::Clean);
}

/// C7: serve is not ready until the index loaded; the file route answers `503` until then.
#[sqlx::test(migrations = false)]
async fn readiness_waits_for_the_index(pool: PgPoolOptions, connect: PgConnectOptions) {
    let on = on();
    let f = Fixture::new(pool, connect, &settings(&on)).await;
    let (_, ui_sha256) = installed(&f).await;
    // The index reads the versions' UI manifest rows: hold that table so the load waits.
    let mut admin = f.h.tdb.admin().await;
    let mut lock = sqlx::Connection::begin(&mut admin).await.unwrap();
    sqlx::query("LOCK TABLE tenant_module_version_file IN ACCESS EXCLUSIVE MODE")
        .execute(&mut *lock)
        .await
        .unwrap();
    let second = replica(&f.h).await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert!(!second.readiness.is_ready(), "the index has not loaded");
    let path = frame_path(f.h.b.slug, &ui_sha256);
    let response = get(&f.h, &second, &f.h.b, &path).await;
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(response.headers()["cache-control"], "no-store");
    assert_eq!(response.headers()["retry-after"], "5");
    lock.rollback().await.unwrap();
    second.wait_ready().await;
    assert_eq!(get(&f.h, &second, &f.h.b, &path).await.status(), StatusCode::OK);
    assert_eq!(second.stop().await, kn_service::Exit::Clean);
}

/// C9: a platform write of the isolated origin reaches the `setting-platform-values` handler,
/// which sends every tenant's sockets one `manifest.changed` through the outbox; a change that
/// leaves the decision as it was sends nothing.
#[sqlx::test(migrations = false)]
async fn origin_change_sends_manifest_changed(pool: PgPoolOptions, connect: PgConnectOptions) {
    let on = on();
    let f = Fixture::new(pool, connect, &settings(&on)).await;
    let (_, ui_sha256) = installed(&f).await;
    let mut ws_a = socket(&f.h, &f.h.a).await;
    let mut ws_b = socket(&f.h, &f.h.b).await;
    let quiet = Duration::from_millis(800);
    while next_within(&mut ws_a, quiet).await.is_some() {}
    while next_within(&mut ws_b, quiet).await.is_some() {}
    // The fixture stored the platform value: find it, then update it.
    let values = format!("/{}/api/admin/setting-values", f.h.a.slug);
    let (status, listed) =
        f.h.call(
            Method::GET,
            &format!("{values}?filter[key]={ORIGIN_SETTING}&filter[scope]=platform"),
            &f.h.a,
            Some(f.h.a.admin),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{listed}");
    let id = listed["data"][0]["id"].as_str().unwrap().to_owned();
    let write = |value: Value| {
        let body = json!({"data": {"type": "setting-values", "id": id, "attributes": {"value": value}}});
        let (h, path) = (&f.h, format!("{values}/{id}"));
        async move { h.call(Method::PATCH, &path, &h.a, Some(h.a.admin), Some(body)).await }
    };
    let (status, body) = write(json!("https://other-modules.example")).await;
    assert!(status.is_success(), "{status} {body}");
    for ws in [&mut ws_a, &mut ws_b] {
        assert_eq!(
            next_within(ws, Duration::from_secs(10)).await,
            Some(json!({"type": "manifest.changed"}))
        );
        assert_eq!(next_within(ws, quiet).await, None, "one frame per change");
    }
    // The served frames follow the stored digest, not the origin: still served.
    let path = frame_path(f.h.b.slug, &ui_sha256);
    assert_eq!(get(&f.h, &f.h.running, &f.h.b, &path).await.status(), StatusCode::OK);
    // A shared origin is refused before anything changes.
    let (status, body) = write(json!(super::module_calls::PUBLIC_BASE)).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["errors"][0]["code"], "SETTING_INVALID", "{body}");
    assert_eq!(body["errors"][0]["meta"]["reason"], "ISOLATED_ORIGIN_SHARED", "{body}");
    assert_eq!(next_within(&mut ws_b, quiet).await, None);
    let _ = ws_a.close(None).await;
    let _ = ws_b.close(None).await;
}
