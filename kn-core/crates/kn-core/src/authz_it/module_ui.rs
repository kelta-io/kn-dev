//! Kn-dev spec p4/08 (module UI) on the core process as `serve` wires it: registered versions with
//! a UI bundle from a local HTTPS host (spec p4/01's stand-in), installed by tenant `b` through the
//! install fixture of spec p4/03 (`module_installs::Fixture`). The file route `core.ui.modules`
//! (C3–C6), the manifest's `moduleBundles` (C7, C8), the package rows (C13, C16) and the
//! uninstall and upgrade blockers (C18). What a browser sees is in kn-dev's
//! `acceptance/modules/tests/module-ui.spec.ts`.

use base64::Engine as _;
use futures::StreamExt as _;
use sha2::Digest as _;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest as _;

use super::module_installs::{Fixture, Version, install_of, permission_row, records, uninstall_of, upgrade_of};
use super::*;
use crate::testing::Served;

const MODULE: &str = "acc-ui";
const CARD: &str = "acc-ui.card";
const OLD: &str = "acc-ui.old";
const REGISTRY: &str = "module-versions";

/// One `components` row the module ships for a block.
pub(super) fn component(key: &str) -> Value {
    json!({
        "key": key, "displayName": "Plan card", "category": "modules", "version": "1.0.0",
        "placements": ["view", "slot"], "codeExport": null,
        "propsSchema": {"type": "object", "additionalProperties": false, "properties": {}},
        "events": [], "slots": [], "testIds": {"root": null, "parts": []},
        "a11y": {"pattern": "region", "notes": "A module block.", "keyboard": []}
    })
}

pub(super) fn sri(bytes: &[u8]) -> String {
    format!(
        "sha256-{}",
        base64::engine::general_purpose::STANDARD.encode(sha2::Sha256::digest(bytes))
    )
}

/// A module version with a UI bundle exposing `blocks`, a `components` row for each, and `extra`
/// package files.
pub(super) struct UiVersion {
    pub(super) module: &'static str,
    pub(super) version: &'static str,
    pub(super) blocks: Vec<&'static str>,
    pub(super) extra: Vec<Value>,
    pub(super) permissions: Value,
}

impl UiVersion {
    pub(super) fn new(version: &'static str, blocks: &[&'static str]) -> Self {
        Self {
            module: MODULE,
            version,
            blocks: blocks.to_vec(),
            extra: Vec::new(),
            permissions: json!({ "system": [], "objects": [] }),
        }
    }

    /// Serves it on the fixture's host; `(its manifest URL, the UI manifest's sha256)`.
    pub(super) fn serve(&self, f: &Fixture) -> (String, String) {
        let prefix = format!("/m/{}/{}/ui", self.module, self.version);
        let mut exposes = serde_json::Map::new();
        let mut files = serde_json::Map::new();
        for (index, key) in self.blocks.iter().enumerate() {
            let path = format!("assets/block-{index}.js");
            let source = format!("export function Block{index}() {{ return null; }} // {}", self.version);
            files.insert(path.clone(), json!(sri(source.as_bytes())));
            exposes.insert(
                (*key).to_owned(),
                json!({"kind": "block", "file": path, "export": format!("Block{index}"), "imports": []}),
            );
            f.files
                .lock()
                .unwrap()
                .insert(format!("{prefix}/{path}"), Served::json(source.into_bytes()));
        }
        let ui = serde_json::to_vec(&json!({
            "name": self.module, "version": self.version, "shared": {}, "exposes": exposes, "files": files,
        }))
        .unwrap();
        let ui_sha256 = core_modules::sha256_hex(&ui);
        f.files
            .lock()
            .unwrap()
            .insert(format!("{prefix}/ui-manifest.json"), Served::json(ui));
        let rows: Vec<Value> = self.blocks.iter().map(|key| component(key)).collect();
        let mut tree = vec![records("components", json!(rows))];
        tree.extend(self.extra.iter().cloned());
        let version = Version {
            id: self.module,
            version: self.version,
            files: tree,
            permissions: self.permissions.clone(),
        };
        let url = f.serve_with(
            &version,
            &json!({ "ui": { "manifest": { "path": "ui/ui-manifest.json", "sha256": ui_sha256 } } }),
        );
        (url, ui_sha256)
    }
}

/// `POST` the registration of `url` as tenant a's admin (a platform admin).
async fn register_url(f: &Fixture, url: &str) -> (StatusCode, Value) {
    let body = json!({ "data": { "type": REGISTRY, "attributes": { "url": url } } });
    f.h.call(
        Method::POST,
        &format!("/{}/api/admin/{REGISTRY}", f.h.a.slug),
        &f.h.a,
        Some(f.h.a.admin),
        Some(body),
    )
    .await
}

/// Registers `version`; `(the registry version's id, its UI manifest's sha256)`.
async fn registered(f: &Fixture, version: &UiVersion) -> (String, String) {
    let (url, ui_sha256) = version.serve(f);
    let (status, body) = register_url(f, &url).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    (resource_id(&body), ui_sha256)
}

async fn delete_registered(f: &Fixture, id: &str) {
    let (status, body) =
        f.h.call(
            Method::DELETE,
            &format!("/{}/api/admin/{REGISTRY}/{id}", f.h.a.slug),
            &f.h.a,
            Some(f.h.a.admin),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
}

fn file_path(ui_sha256: &str, file: &str) -> String {
    format!("/ui/modules/{MODULE}/{ui_sha256}/{file}")
}

/// The status of a public `GET` of `path` on `running`.
pub(super) async fn file_status(h: &Harness, running: &Running, path: &str) -> StatusCode {
    h.http.get(running.url(path)).send().await.unwrap().status()
}

/// Waits up to 10 s for `path` on `running` to answer `expected`.
pub(super) async fn file_becomes(h: &Harness, running: &Running, path: &str, expected: StatusCode) {
    let mut status = file_status(h, running, path).await;
    for _ in 0..100 {
        if status == expected {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
        status = file_status(h, running, path).await;
    }
    assert_eq!(status, expected, "{path}");
}

/// A second core process on the same database and NATS.
pub(super) async fn replica(h: &Harness) -> Running {
    Running::start(h.db.clone(), h.nats.clone()).await
}

/// The `ui-module-bundles` included in tenant b's manifest (`safe` for the safe one).
async fn bundles(f: &Fixture, safe: bool) -> Vec<Value> {
    let path = if safe {
        format!("/{}/api/ui/safe/manifest", f.h.b.slug)
    } else {
        format!("/{}/api/ui/manifest", f.h.b.slug)
    };
    let (status, body) = f.h.get(&path, &f.h.b, f.h.b.admin).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body["included"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|r| r["type"] == json!("ui-module-bundles"))
        .cloned()
        .collect()
}

/// A tenant view of tenant b placing `key`.
async fn placed(f: &Fixture, name: &str, key: &str) -> Uuid {
    let attributes = json!({
        "name": name, "displayName": "Plans", "area": "app", "active": true, "published": true,
        "definition": {"schemaVersion": 1, "state": {}, "sources": {}, "actions": {}, "nodes": [
            {"kind": "component", "id": "card", "type": key, "componentVersion": "1.0.0",
             "props": {}, "slots": {}, "events": {}}
        ]}
    });
    let (status, body) = f.h.post(&f.h.b, f.h.b.admin, "ui-views", attributes).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    resource_id(&body).parse().unwrap()
}

/// The `(code, meta)` of a plan's blockers.
fn blockers(plan: &Value) -> Vec<(String, Value)> {
    plan["data"]["attributes"]["blockers"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|b| (b["code"].as_str().unwrap_or_default().to_owned(), b["meta"].clone()))
        .collect()
}

async fn components_count(f: &Fixture, key: &str) -> i64 {
    let mut admin = f.h.tdb.admin().await;
    sqlx::query_scalar("SELECT count(*) FROM component WHERE tenant_id = $1 AND key = $2")
        .bind(f.h.b.uuid())
        .bind(key)
        .fetch_one(&mut admin)
        .await
        .unwrap()
}

/// C1, C3: a tenant version's bundle is never served, even at its own `uiSha256`: only a registry
/// version's files are.
#[sqlx::test(migrations = false)]
async fn a_tenant_version_is_never_served(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let (url, ui_sha256) = UiVersion::new("1.0.0", &[CARD]).serve(&f);
    let body = json!({ "data": { "type": REGISTRY, "attributes": { "url": url } } });
    let (status, body) =
        f.h.call(
            Method::POST,
            &api_path(&f.h.b, REGISTRY),
            &f.h.b,
            Some(f.h.b.admin),
            Some(body),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["data"]["attributes"]["source"], "tenant", "{body}");
    for file in ["ui-manifest.json", "assets/block-0.js"] {
        let response =
            f.h.http
                .get(f.h.running.url(&file_path(&ui_sha256, file)))
                .send()
                .await
                .unwrap();
        assert_eq!(response.status(), StatusCode::NOT_FOUND, "{file}");
        assert_eq!(response.headers()["cache-control"], "no-store");
    }
}

/// C3, C6: the index is one labelled platform read of the registry (`module-ui-read`), withdrawn
/// versions included; no tenant transaction is involved.
#[sqlx::test(migrations = false)]
async fn the_index_loads_by_labelled_platform_read(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let (id, ui_sha256) = registered(&f, &UiVersion::new("1.0.0", &[CARD])).await;
    assert_eq!(core_modules::ui_files::UI_READ, "module-ui-read");
    let store = core_modules::ui_files::PgUiStore::new(
        f.h.db.clone(),
        Arc::new(core_modules::store::PgBlobs),
        Arc::new(|| 1000),
    );
    let loaded = core_modules::ui_files::UiStore::load(&store).await.unwrap();
    let ours: Vec<_> = loaded.iter().filter(|ui| ui.module_id == MODULE).collect();
    assert_eq!(ours.len(), 1, "{loaded:?}");
    assert_eq!(ours[0].version_id.to_string(), id);
    assert_eq!(ours[0].ui_sha256, ui_sha256);
    assert!(ours[0].files.contains_key("ui-manifest.json"));
    assert!(ours[0].files.contains_key("assets/block-0.js"));
    // The served copy answers from this index once the registration's event reached it.
    let path = file_path(&ui_sha256, "assets/block-0.js");
    file_becomes(&f.h, &f.h.running, &path, StatusCode::OK).await;
    let response = f.h.http.get(f.h.running.url(&path)).send().await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["content-type"], "text/javascript; charset=utf-8");
    assert_eq!(response.headers()["cache-control"], core_modules::ui_files::IMMUTABLE);
}

/// C6, rule 3: a second process's index changes only on `kn.config.module-versions.changed`: a
/// registration and a delete reach it, a direct row change alone does not.
#[sqlx::test(migrations = false)]
async fn the_index_changes_only_on_the_registry_event(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let second = replica(&f.h).await;
    second.wait_ready().await;
    let (one, one_sha) = registered(&f, &UiVersion::new("1.0.0", &[CARD])).await;
    let one_path = file_path(&one_sha, "ui-manifest.json");
    file_becomes(&f.h, &second, &one_path, StatusCode::OK).await;

    // A direct delete of the rows, with no event: the second process still serves them.
    let mut admin = f.h.tdb.admin().await;
    let one_id: Uuid = one.parse().unwrap();
    sqlx::query("DELETE FROM module_version_file WHERE version_id = $1")
        .bind(one_id)
        .execute(&mut admin)
        .await
        .unwrap();
    sqlx::query("DELETE FROM module_version WHERE id = $1")
        .bind(one_id)
        .execute(&mut admin)
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(file_status(&f.h, &second, &one_path).await, StatusCode::OK);

    // The next registration's event reloads it: the new version is served and the deleted one
    // is gone.
    let (two, two_sha) = registered(&f, &UiVersion::new("1.1.0", &[CARD])).await;
    let two_path = file_path(&two_sha, "ui-manifest.json");
    file_becomes(&f.h, &second, &two_path, StatusCode::OK).await;
    assert_eq!(file_status(&f.h, &second, &one_path).await, StatusCode::NOT_FOUND);

    // A delete through the route reaches it too.
    delete_registered(&f, &two).await;
    file_becomes(&f.h, &second, &two_path, StatusCode::NOT_FOUND).await;
    assert_eq!(second.stop().await, kn_service::Exit::Clean);
}

/// C6: serve is not ready until the index loaded; the file route answers `503` until then.
#[sqlx::test(migrations = false)]
async fn readiness_waits_for_the_index(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let (_, ui_sha256) = registered(&f, &UiVersion::new("1.0.0", &[CARD])).await;
    // The index reads the UI manifest's blob: hold the blob table so the load waits.
    let mut admin = f.h.tdb.admin().await;
    let mut lock = sqlx::Connection::begin(&mut admin).await.unwrap();
    sqlx::query("LOCK TABLE module_blob IN ACCESS EXCLUSIVE MODE")
        .execute(&mut *lock)
        .await
        .unwrap();
    let second = replica(&f.h).await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert!(!second.readiness.is_ready(), "the index has not loaded");
    let path = file_path(&ui_sha256, "ui-manifest.json");
    let response = f.h.http.get(second.url(&path)).send().await.unwrap();
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(response.headers()["cache-control"], "no-store");
    lock.rollback().await.unwrap();
    second.wait_ready().await;
    assert_eq!(file_status(&f.h, &second, &path).await, StatusCode::OK);
    assert_eq!(second.stop().await, kn_service::Exit::Clean);
}

/// C7: the manifest's `moduleBundles` come from the index and the install rows; no blob is read,
/// so a damaged blob changes nothing there.
#[sqlx::test(migrations = false)]
async fn the_manifest_reads_no_blob(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let (id, ui_sha256) = registered(&f, &UiVersion::new("1.0.0", &[CARD])).await;
    let (install, _) = f.install(&id).await;
    f.settled(install).await;
    let mut admin = f.h.tdb.admin().await;
    let damaged = sqlx::query("UPDATE module_blob SET content = '\\x00'::bytea WHERE sha256 = $1")
        .bind(&ui_sha256)
        .execute(&mut admin)
        .await
        .unwrap();
    assert_eq!(damaged.rows_affected(), 1);
    let bundles = bundles(&f, false).await;
    assert_eq!(bundles.len(), 1, "{bundles:?}");
    let bundle = &bundles[0];
    assert_eq!(bundle["id"], json!(install.to_string()));
    let attributes = &bundle["attributes"];
    assert_eq!(attributes["moduleId"], MODULE);
    assert_eq!(attributes["version"], "1.0.0");
    assert_eq!(
        attributes["manifest"],
        json!(format!("/ui/modules/{MODULE}/{ui_sha256}/ui-manifest.json"))
    );
    let hex = hex_of(attributes["integrity"].as_str().unwrap());
    assert_eq!(
        hex, ui_sha256,
        "the integrity is the stored digest, not the damaged bytes'"
    );
    assert_eq!(attributes["exposes"][CARD]["kind"], "block");
}

fn hex_of(integrity: &str) -> String {
    let encoded = integrity.strip_prefix("sha256-").unwrap();
    let bytes = base64::engine::general_purpose::STANDARD.decode(encoded).unwrap();
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// C7, C1 (b): the safe manifest has no module bundle (spec p2/41 R23: it reads no tenant row).
#[sqlx::test(migrations = false)]
async fn safe_manifest_has_no_module_bundles(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let (id, _) = registered(&f, &UiVersion::new("1.0.0", &[CARD])).await;
    let (install, _) = f.install(&id).await;
    f.settled(install).await;
    assert_eq!(bundles(&f, false).await.len(), 1);
    assert!(bundles(&f, true).await.is_empty());
}

/// C8: an apply, a disable and a settle each commit a `tenant-modules` change, which changes
/// `moduleBundles`: each reaches the tenant's socket as one `manifest.changed`, and another
/// tenant's socket hears nothing.
#[sqlx::test(migrations = false)]
async fn tenant_modules_changed_sends_manifest_changed(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let mut ws = socket(&h, &h.b).await;
    let mut foreign = socket(&h, &h.a).await;
    let quiet = Duration::from_millis(800);
    while next_within(&mut ws, quiet).await.is_some() {}
    while next_within(&mut foreign, quiet).await.is_some() {}
    let install = Uuid::now_v7();
    for (change, fields) in [
        (kn_nats::config::ConfigChange::Created, Vec::new()),
        (kn_nats::config::ConfigChange::Updated, vec!["enabled".to_owned()]),
        (kn_nats::config::ConfigChange::Updated, vec!["status".to_owned()]),
    ] {
        let scope = h.scope(&h.b).await;
        let mut tx = h.db.begin_tenant(&scope).await.unwrap();
        let event = kn_nats::config::ConfigChanged {
            collection: "tenant-modules".to_owned(),
            record_id: install,
            change,
            version: None,
            changed_fields: fields,
            parents: std::collections::BTreeMap::new(),
        };
        let pending = core_events::emit_config_changed(&h.emitter, &mut tx, &kn_nats::EventContext::default(), event)
            .await
            .unwrap();
        h.emitter.outbox().commit(tx, vec![pending]).await.unwrap();
        assert_eq!(
            next_within(&mut ws, Duration::from_secs(10)).await,
            Some(json!({"type": "manifest.changed"}))
        );
        assert_eq!(next_within(&mut ws, quiet).await, None, "one frame per change");
    }
    assert_eq!(next_within(&mut foreign, Duration::from_millis(100)).await, None);
    let _ = ws.close(None).await;
}

pub(super) type Ws = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

/// A realtime socket of `tenant`'s admin, as the edge opens it.
pub(super) async fn socket(h: &Harness, tenant: &T) -> Ws {
    let path = format!("/{}/ws/realtime", tenant.slug);
    let cexp = i64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs(),
    )
    .unwrap()
        + 3600;
    let assertion = h.running.signer.for_socket(
        crate::AUDIENCE,
        tenant.uuid(),
        tenant.admin,
        &path,
        cexp,
        &Uuid::now_v7().to_string(),
    );
    let mut request = format!("ws://{}{path}", h.running.addr).into_client_request().unwrap();
    let headers = request.headers_mut();
    headers.insert(kn_service::assertion::HEADER, assertion.parse().unwrap());
    headers.insert(
        "sec-websocket-protocol",
        "kn.realtime.v1, kn.bearer.not-read-by-core".parse().unwrap(),
    );
    let (ws, _) = tokio_tungstenite::connect_async(request).await.unwrap();
    ws
}

pub(super) async fn next_within(ws: &mut Ws, within: Duration) -> Option<Value> {
    let deadline = tokio::time::Instant::now() + within;
    loop {
        let frame = tokio::time::timeout_at(deadline, ws.next()).await.ok()?;
        match frame {
            Some(Ok(Message::Text(text))) => return Some(serde_json::from_str(text.as_str()).unwrap()),
            Some(Ok(Message::Close(frame))) => panic!("closed: {frame:?}"),
            Some(Ok(_)) => {}
            other => panic!("socket ended: {other:?}"),
        }
    }
}

/// C13: the `components` rows are written as the module host, the module's `ui-*` rows as the
/// consenting admin, each with the apply's id.
#[sqlx::test(migrations = false)]
async fn ui_rows_run_as_the_admin_and_components_as_module_host(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let mut version = UiVersion::new("1.0.0", &[CARD]);
    version.extra = vec![
        records(
            "ui-views",
            json!([{
                "name": "acc-ui.plans", "displayName": "Plans", "area": "app", "active": true, "published": true,
                "definition": {"schemaVersion": 1, "state": {}, "sources": {}, "actions": {}, "nodes": [
                    {"kind": "component", "id": "card", "type": CARD, "componentVersion": "1.0.0",
                     "props": {}, "slots": {}, "events": {}}
                ]}
            }]),
        ),
        records(
            "ui-messages",
            json!([{"key": "module.acc-ui.title", "locale": "en", "area": "app", "text": "{count} plans"}]),
        ),
    ];
    let (id, _) = registered(&f, &version).await;
    let (install, apply) = f.install(&id).await;
    assert_eq!(f.settled(install).await.status, "active");
    let mut admin = f.h.tdb.admin().await;
    let history: Vec<(String, String, Option<Uuid>)> = sqlx::query_as(
        "SELECT c.name, v.change_source, v.changed_by FROM record_version v JOIN collection c \
         ON c.tenant_id = v.tenant_id AND c.id = v.collection_id WHERE v.tenant_id = $1 AND v.apply_id = $2 \
         ORDER BY c.name",
    )
    .bind(f.h.b.uuid())
    .bind(apply)
    .fetch_all(&mut admin)
    .await
    .unwrap();
    let by = |name: &str| -> Vec<Option<Uuid>> {
        history
            .iter()
            .filter(|(c, _, _)| c == name)
            .map(|(_, _, by)| *by)
            .collect()
    };
    assert_eq!(by("components"), [None], "{history:?}");
    assert_eq!(by("ui-views"), [Some(f.h.b.admin)], "{history:?}");
    assert_eq!(by("ui-messages"), [Some(f.h.b.admin)], "{history:?}");
    assert!(history.iter().all(|(_, source, _)| source == "APPLY"), "{history:?}");
}

/// C16: an install's components rows carry its package key and version, and are in that tenant's
/// catalog only; kn-dev spec p4/14 C17: an isolated (tenant) version's rows too.
#[sqlx::test(migrations = false)]
async fn components_rows_carry_module_provenance(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(
        pool,
        connect,
        &[("edge.isolated-ui.origin", "\"https://kelta-modules.example\"")],
    )
    .await;
    let (id, _) = registered(&f, &UiVersion::new("1.0.0", &[CARD])).await;
    let (install, _) = f.install(&id).await;
    f.settled(install).await;
    let mut admin = f.h.tdb.admin().await;
    let provenance: Vec<(String, String, String)> = sqlx::query_as(
        "SELECT package_key, natural_key, package_version FROM package_resource \
         WHERE tenant_id = $1 AND resource_type = 'components'",
    )
    .bind(f.h.b.uuid())
    .fetch_all(&mut admin)
    .await
    .unwrap();
    let ours: Vec<_> = provenance.iter().filter(|(_, key, _)| key.contains(CARD)).collect();
    assert_eq!(ours.len(), 1, "{provenance:?}");
    assert_eq!(ours[0].0, format!("module:{MODULE}"));
    assert_eq!(ours[0].2, "1.0.0");
    let listed = |tenant: &T| {
        let path = format!("{}?filter[key]={CARD}", api_path(tenant, "components"));
        let h = &f.h;
        let tenant = tenant.clone();
        async move {
            let (status, body) = h.get(&path, &tenant, tenant.admin).await;
            assert_eq!(status, StatusCode::OK, "{body}");
            body["data"].as_array().unwrap().len()
        }
    };
    assert_eq!(listed(&f.h.b).await, 1);
    assert_eq!(listed(&f.h.a).await, 0, "another tenant's catalog has no such row");

    // An isolated version: tenant b's own, installed with isolated UI on.
    let mut isolated = UiVersion::new("2.0.0", &["acc-iso.chart"]);
    isolated.module = "acc-iso";
    let (url, _) = isolated.serve(&f);
    let body = json!({ "data": { "type": REGISTRY, "attributes": { "url": url } } });
    let (status, body) =
        f.h.call(
            Method::POST,
            &api_path(&f.h.b, REGISTRY),
            &f.h.b,
            Some(f.h.b.admin),
            Some(body),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (install, _) = f.install(&resource_id(&body)).await;
    assert_eq!(f.settled(install).await.status, "active");
    let provenance: Vec<(String, String)> = sqlx::query_as(
        "SELECT package_key, package_version FROM package_resource \
         WHERE tenant_id = $1 AND resource_type = 'components' AND natural_key LIKE '%acc-iso.chart%'",
    )
    .bind(f.h.b.uuid())
    .fetch_all(&mut admin)
    .await
    .unwrap();
    assert_eq!(provenance, [("module:acc-iso".to_owned(), "2.0.0".to_owned())]);
}

/// C16: a disabled install keeps its components rows; its bundle leaves the manifest.
#[sqlx::test(migrations = false)]
async fn disable_keeps_components_rows(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let (id, _) = registered(&f, &UiVersion::new("1.0.0", &[CARD])).await;
    let (install, _) = f.install(&id).await;
    f.settled(install).await;
    let (status, body) = f.patch_enabled(install, false, false).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    f.settled(install).await;
    assert_eq!(components_count(&f, CARD).await, 1);
    assert!(bundles(&f, false).await.is_empty());
}

/// C18: an uninstall while a tenant view places the module's component is `MODULE_ROW_IN_USE`
/// with the dependants; removing the view lets it through, and the row goes.
#[sqlx::test(migrations = false)]
async fn host_row_in_use_is_a_blocker_with_dependants(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let (id, _) = registered(&f, &UiVersion::new("1.0.0", &[CARD])).await;
    let (install, _) = f.install(&id).await;
    f.settled(install).await;
    let view = placed(&f, "tenant.plans", CARD).await;
    let planned = uninstall_of(install, false);
    let (status, plan) = f.plan(&planned).await;
    assert_eq!(status, StatusCode::OK, "{plan}");
    let found = blockers(&plan);
    assert_eq!(found.len(), 1, "{plan}");
    assert_eq!(found[0].0, "MODULE_ROW_IN_USE");
    assert_eq!(
        found[0].1,
        json!({"type": "components", "key": CARD, "dependants": [{"type": "ui-views", "key": "tenant.plans"}]})
    );
    let (status, body) =
        f.h.call(
            Method::DELETE,
            &format!("{}/{view}", api_path(&f.h.b, "ui-views")),
            &f.h.b,
            Some(f.h.b.admin),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    f.applied(&planned, true).await;
    assert_eq!(components_count(&f, CARD).await, 0);
}

/// C18: an upgrade that drops a component a tenant view places is the same blocker.
#[sqlx::test(migrations = false)]
async fn upgrade_dropping_a_used_host_row_is_a_blocker(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let (one, _) = registered(&f, &UiVersion::new("1.0.0", &[CARD, OLD])).await;
    let (install, _) = f.install(&one).await;
    f.settled(install).await;
    placed(&f, "tenant.old-plans", OLD).await;
    let (two, _) = registered(&f, &UiVersion::new("1.1.0", &[CARD])).await;
    let (status, plan) = f.plan(&upgrade_of(install, &two)).await;
    assert_eq!(status, StatusCode::OK, "{plan}");
    let found = blockers(&plan);
    assert_eq!(found.len(), 1, "{plan}");
    assert_eq!(found[0].0, "MODULE_ROW_IN_USE");
    assert_eq!(found[0].1["key"], OLD);
    assert_eq!(
        found[0].1["dependants"],
        json!([{"type": "ui-views", "key": "tenant.old-plans"}])
    );
}

/// C18: a removed permission still takes its grant rows with it (spec p4/03 C27's cascade): only
/// host rows placed by a surviving row block.
#[sqlx::test(migrations = false)]
async fn permission_grants_still_cascade(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let mut version = UiVersion::new("1.0.0", &[CARD]);
    version.extra = vec![records("permissions", json!([permission_row("ACC_UI__USE")]))];
    version.permissions = json!({ "system": ["ACC_UI__USE"], "objects": [] });
    let (id, _) = registered(&f, &version).await;
    let (install, _) = f.install(&id).await;
    f.settled(install).await;
    let planned = uninstall_of(install, false);
    let (status, plan) = f.plan(&planned).await;
    assert_eq!(status, StatusCode::OK, "{plan}");
    assert_eq!(blockers(&plan), Vec::new(), "{plan}");
    f.applied(&planned, true).await;
    assert_eq!(
        f.h.count(
            "SELECT count(*) FROM permission WHERE tenant_id = $1 AND name = 'ACC_UI__USE'",
            &f.h.b
        )
        .await,
        0
    );
    assert_eq!(components_count(&f, CARD).await, 0);
}

/// C2: the install plan's consent shows the bundle's disclosure.
#[sqlx::test(migrations = false)]
async fn the_install_plan_discloses_same_origin(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let (id, ui_sha256) = registered(&f, &UiVersion::new("1.0.0", &[CARD])).await;
    let (status, plan) = f.plan(&install_of(&id)).await;
    assert_eq!(status, StatusCode::OK, "{plan}");
    let ui = &plan["data"]["attributes"]["consent"]["ui"];
    assert_eq!(ui["sha256"], ui_sha256, "{plan}");
    assert_eq!(ui["runs"], "same-origin");
    assert_eq!(ui["components"][0]["key"], CARD);
    assert_eq!(ui["disclosure"], core_modules::plan::UI_DISCLOSURE);
}
