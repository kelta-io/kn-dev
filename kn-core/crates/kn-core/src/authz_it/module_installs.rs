//! Spec p4/03 (install, consent, upgrade and uninstall) on the core process as `serve` wires it:
//! the module versions come from a local HTTPS host (the test-only CA), the module itself is a
//! recording HTTPS server at the install's base URL that answers the lifecycle notices, and a
//! stand-in of kn-identity's grant route issues the principal tokens. What a client sees is in
//! kn-dev's `acceptance/modules/tests/install-consent.spec.ts`; these cases check what only the
//! database, the job queue and the module's side show.

use std::collections::HashMap;

use super::apply_prereqs::pat;
use std::net::{IpAddr, UdpSocket};

use futures::StreamExt as _;
use futures::future::BoxFuture;
use kn_egress::Lookup;

use super::module_calls::{Answer, StandIn, https_module_on, identity, token_answer};
use super::*;
use crate::testing::{Served, ServedRoutes, https_routes};

pub(crate) mod route_calls;
pub(crate) mod routes;
mod user_entitlements;
mod validation_rules;
mod wasm;

const VERSIONS: &str = "module-versions";
const INSTALLS: &str = "tenant-modules";
const PLANS: &str = "tenant-module-plans";
const APPLIES: &str = "tenant-module-applies";
const TOKEN_CANARY: &str = "p403-principal-token-canary";

/// The module's tree file `records/<type>.json`.
pub(super) fn records(kind: &str, mut rows: Value) -> Value {
    if kind == "collections"
        && let Some(rows) = rows.as_array_mut()
    {
        for row in rows {
            crate::testing::add_id_prefix(row);
        }
    }
    json!({ "path": format!("records/{kind}.json"), "content": json!({ "collection": kind, "records": rows }).to_string() })
}

fn collection_row(name: &str, display: &str) -> Value {
    json!({ "name": name, "displayName": display })
}

pub(super) fn permission_row(name: &str) -> Value {
    json!({
        "name": name, "displayName": name, "description": "A permission a module defines",
        "category": "Modules", "sortOrder": 10, "setupGrade": false, "platformOnly": false, "dataActions": []
    })
}

/// One served version: its tree files and the grants its manifest asks for.
pub(super) struct Version<'a> {
    pub(super) id: &'a str,
    pub(super) version: &'a str,
    pub(super) files: Vec<Value>,
    pub(super) permissions: Value,
}

/// This machine's address on its default route: not loopback, so a module call's `NeverLocal`
/// admits it (kn-dev spec p4/02 C11). Connecting a UDP socket sends nothing.
fn local_address() -> IpAddr {
    let socket = UdpSocket::bind("0.0.0.0:0").unwrap();
    socket.connect("192.0.2.1:9").unwrap();
    let ip = socket.local_addr().unwrap().ip();
    assert!(!core_modules::call::is_local(ip), "no non-loopback address: {ip}");
    ip
}

/// Resolves every name to one address, as the module needs.
struct Resolves(IpAddr);

impl Lookup for Resolves {
    fn lookup(&self, _host: String, _port: u16) -> BoxFuture<'static, std::io::Result<Vec<IpAddr>>> {
        let ip = self.0;
        Box::pin(async move { Ok(vec![ip]) })
    }
}

/// The host of the version files, the module at the base URL and the identity stand-in.
pub(super) struct Fixture {
    pub(super) h: Harness,
    pub(super) files_port: u16,
    pub(super) files: ServedRoutes,
    pub(super) module: StandIn,
    _identity: StandIn,
}

impl Fixture {
    pub(super) async fn new(pool: PgPoolOptions, connect: PgConnectOptions, settings: &[(&str, &str)]) -> Self {
        Self::build(pool, connect, settings, false).await
    }

    /// [`Self::new`] on a NATS server of its own, which a test may restart.
    pub(super) async fn private(pool: PgPoolOptions, connect: PgConnectOptions, settings: &[(&str, &str)]) -> Self {
        Self::build(pool, connect, settings, true).await
    }

    pub(super) async fn build(
        pool: PgPoolOptions,
        connect: PgConnectOptions,
        settings: &[(&str, &str)],
        private: bool,
    ) -> Self {
        let files: ServedRoutes = Arc::new(Mutex::new(HashMap::new()));
        let (files_port, _) = https_routes(files.clone()).await;
        let ip = local_address();
        let module = https_module_on(ip, Answer::ok("{}")).await;
        let identity = identity(token_answer(TOKEN_CANARY, 900)).await;
        let hosts = format!("[\"localhost:{files_port}\", \"localhost:{}\"]", module.port);
        let public = format!("\"{}\"", super::module_calls::PUBLIC_BASE);
        let mut all = vec![
            ("net.egress.allowed-hosts", hosts.as_str()),
            (core_modules::call::PUBLIC_BASE_URL, public.as_str()),
            ("modules.notices.backoff-seconds", "1"),
        ];
        all.extend_from_slice(settings);
        let url = url::Url::parse(&format!("http://127.0.0.1:{}", identity.port)).unwrap();
        let lookup = core_modules::call::SharedLookup(Arc::new(Resolves(ip)));
        let h = Harness::with_module_calls_on(pool, connect, &all, url, lookup, private).await;
        Self {
            h,
            files_port,
            files,
            module,
            _identity: identity,
        }
    }

    /// Installs a module with the collection `acc_mirror_items`, `writableBy: module`, and
    /// `acc_mirror_notes`, which anyone may write.
    pub(super) async fn installed_mirror(&self) -> Row {
        let mut marked = collection_row("acc_mirror_items", "Mirror");
        marked["writableBy"] = json!("module");
        // The owner field is a field of the same package, written after its collection: the owner
        // rule accepts it inside the apply and judges the field's row when it is created.
        marked["ownerField"] = json!("member");
        marked["ownerScope"] = json!("PORTAL");
        let member = json!({ "collectionId": "acc_mirror_items", "name": "member", "fieldType": "LOOKUP",
            "displayName": "Member", "referenceCollectionId": "users" });
        let version = self
            .stored(&Version {
                id: "acc-mirror",
                version: "1.0.0",
                files: vec![
                    records(
                        "collections",
                        json!([marked, collection_row("acc_mirror_notes", "Notes")]),
                    ),
                    records("fields", json!([member])),
                    records("permissions", json!([permission_row("ACC_MIRROR__USE")])),
                ],
                permissions: json!({ "system": ["ACC_MIRROR__USE"], "objects": [
                    { "collection": "acc_mirror_items", "actions": ["read", "create", "edit"] }] }),
            })
            .await;
        // The mark is an access attribute, so the plan asks for the admin's explicit allowance.
        let applied = self.applied(&install_of(&version), true).await;
        let install: Uuid = applied["data"]["relationships"]["tenantModule"]["data"]["id"]
            .as_str()
            .unwrap()
            .parse()
            .unwrap();
        let row = self.settled(install).await;
        assert_eq!(row.status, "active", "{row:?}");
        row
    }

    pub(super) fn base_url(&self) -> String {
        format!("https://localhost:{}", self.module.port)
    }

    /// Serves `version`; its manifest's URL.
    pub(super) fn serve(&self, version: &Version<'_>) -> String {
        self.serve_with(version, &json!({}))
    }

    /// Serves `version` with the manifest members `extra` laid over it (kn-dev spec p4/04:
    /// `actions`, `jobs`, `credentials`, `egress`); its manifest's URL.
    pub(super) fn serve_with(&self, version: &Version<'_>, extra: &Value) -> String {
        let mut files = vec![json!({
            "path": "package.json",
            "content": json!({ "formatVersion": 1, "id": version.id, "settingNamespaces": [] }).to_string()
        })];
        files.extend(version.files.iter().cloned());
        let package = serde_json::to_vec(&json!({ "formatVersion": 1, "files": files })).unwrap();
        let mut manifest = json!({
            "protocolVersion": 2,
            "id": version.id,
            "version": version.version,
            "name": format!("Module {}", version.id),
            "tier": "tenant",
            "baseUrl": self.base_url(),
            "permissions": version.permissions,
            "package": { "path": "kn-package.json", "sha256": core_modules::sha256_hex(&package) }
        });
        for (member, value) in extra.as_object().into_iter().flatten() {
            manifest[member] = value.clone();
        }
        let manifest = serde_json::to_vec(&manifest).unwrap();
        let prefix = format!("/m/{}/{}", version.id, version.version);
        let mut routes = self.files.lock().unwrap();
        routes.insert(format!("{prefix}/kn-module.json"), Served::json(manifest));
        routes.insert(format!("{prefix}/kn-package.json"), Served::json(package));
        format!("https://localhost:{}{prefix}/kn-module.json", self.files_port)
    }

    /// Serves and fetches `version` into tenant `b`'s store; the stored version's id.
    pub(super) async fn stored(&self, version: &Version<'_>) -> String {
        self.stored_with(version, &json!({})).await
    }

    /// [`Fixture::stored`] of a version whose manifest also has the members `extra`.
    pub(super) async fn stored_with(&self, version: &Version<'_>, extra: &Value) -> String {
        let url = self.serve_with(version, extra);
        let request = json!({ "data": { "type": VERSIONS, "attributes": { "url": url } } });
        // Right after another install this replica's authorization bundle may still converge:
        // a `503 DATABASE_BUSY` is retried, as a client would.
        let (mut status, mut body) = (StatusCode::SERVICE_UNAVAILABLE, Value::Null);
        for _ in 0..50 {
            (status, body) = self
                .h
                .call(
                    Method::POST,
                    &api_path(&self.h.b, VERSIONS),
                    &self.h.b,
                    Some(self.h.b.admin),
                    Some(request.clone()),
                )
                .await;
            if status != StatusCode::SERVICE_UNAVAILABLE {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert_eq!(status, StatusCode::CREATED, "{body}");
        resource_id(&body)
    }

    pub(super) async fn plan(&self, planned: &Value) -> (StatusCode, Value) {
        let body = request_body(PLANS, planned, None, false);
        let path = api_path(&self.h.b, PLANS);
        self.h
            .call(Method::POST, &path, &self.h.b, Some(self.h.b.admin), Some(body))
            .await
    }

    /// The digest of a plan of `planned` with no blocker.
    pub(super) async fn digest(&self, planned: &Value) -> String {
        let (status, body) = self.plan(planned).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["data"]["attributes"]["blockers"], json!([]), "{body}");
        body["data"]["id"].as_str().unwrap().to_owned()
    }

    pub(super) async fn apply(&self, planned: &Value, digest: &str, destructive: bool) -> (StatusCode, Value) {
        let body = request_body(APPLIES, planned, Some(digest), destructive);
        let path = api_path(&self.h.b, APPLIES);
        self.h
            .call(Method::POST, &path, &self.h.b, Some(self.h.b.admin), Some(body))
            .await
    }

    /// Plans and applies `planned`; the committed apply's resource.
    pub(super) async fn applied(&self, planned: &Value, destructive: bool) -> Value {
        let digest = self.digest(planned).await;
        let (status, body) = self.apply(planned, &digest, destructive).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        body
    }

    /// Installs the stored version `version`; the install's id and the apply's id.
    pub(super) async fn install(&self, version: &str) -> (Uuid, Uuid) {
        let applied = self.applied(&install_of(version), false).await;
        let install = applied["data"]["relationships"]["tenantModule"]["data"]["id"]
            .as_str()
            .unwrap()
            .parse()
            .unwrap();
        (install, resource_id(&applied).parse().unwrap())
    }

    pub(super) async fn patch_enabled(&self, install: Uuid, enabled: bool, amr_pat: bool) -> (StatusCode, Value) {
        let path = format!("{}/{install}", api_path(&self.h.b, INSTALLS));
        let body = json!({ "data": { "type": INSTALLS, "id": install, "attributes": { "enabled": enabled } } });
        if amr_pat {
            pat(&self.h, Method::PATCH, &path, &self.h.b, self.h.b.admin, Some(body)).await
        } else {
            self.h
                .call(Method::PATCH, &path, &self.h.b, Some(self.h.b.admin), Some(body))
                .await
        }
    }

    /// The install row once every notice settled (30 s at most). A loaded CI runner has taken
    /// over 15 s; a settle over 10 s is logged and a timeout shows the notices' job state, so a
    /// failure tells which side stalled.
    pub(super) async fn settled(&self, install: Uuid) -> Row {
        let started = std::time::Instant::now();
        let mut row = self.row(install).await.unwrap();
        while row.notice_sequence != row.delivered_sequence && started.elapsed() < Duration::from_secs(30) {
            tokio::time::sleep(Duration::from_millis(100)).await;
            row = self.row(install).await.unwrap();
        }
        let elapsed = started.elapsed();
        if row.notice_sequence != row.delivered_sequence {
            let jobs = self.notice_jobs(install).await;
            panic!("notices never settled in {elapsed:?}: {row:?}; notices and their jobs: {jobs:#}");
        }
        if elapsed > Duration::from_secs(10) {
            eprintln!("install {install}: notices settled in {elapsed:?}");
        }
        row
    }

    /// The install's unsettled notices, each with its lifecycle-notice job rows (queued and dead).
    async fn notice_jobs(&self, install: Uuid) -> Value {
        let mut admin = self.h.tdb.admin().await;
        sqlx::query_scalar::<_, Value>(
            "SELECT COALESCE(jsonb_agg(jsonb_build_object( \
               'notice', n.id, 'sequence', n.sequence, 'event', n.event, 'state', n.state, \
               'createdAt', n.created_at, 'now', now(), \
               'jobs', (SELECT COALESCE(jsonb_agg(jsonb_build_object('id', j.id, 'runAt', j.run_at, \
                   'attempts', j.attempts, 'maxAttempts', j.max_attempts, 'lease', j.lease, \
                   'leasedUntil', j.leased_until, 'lastError', j.last_error, 'createdAt', j.created_at)), '[]') \
                 FROM job_queue j WHERE j.kind = $2 AND j.payload->>'noticeId' = n.id::text), \
               'dead', (SELECT COALESCE(jsonb_agg(jsonb_build_object('id', d.id, 'attempts', d.attempts, \
                   'lastError', d.last_error, 'reason', d.reason, 'deadAt', d.dead_at)), '[]') \
                 FROM job_queue_dead d WHERE d.kind = $2 AND d.payload->>'noticeId' = n.id::text)) \
             ORDER BY n.sequence), '[]') \
             FROM tenant_module_notice n WHERE n.tenant_module_id = $1",
        )
        .bind(install)
        .bind(core_modules::installs::NOTICE_KIND)
        .fetch_one(&mut admin)
        .await
        .unwrap_or_else(|error| Value::String(format!("unreadable: {error}")))
    }

    pub(super) async fn row(&self, install: Uuid) -> Option<Row> {
        let mut admin = self.h.tdb.admin().await;
        sqlx::query_as::<_, (String, bool, Option<Value>, Option<String>, i32, i32, Uuid, Value)>(
            "SELECT status, enabled, last_error, acknowledged_version, notice_sequence, delivered_sequence, \
             principal_id, grants FROM tenant_module WHERE id = $1",
        )
        .bind(install)
        .fetch_optional(&mut admin)
        .await
        .unwrap()
        .map(
            |(status, enabled, last_error, acknowledged, notice_sequence, delivered_sequence, principal, grants)| Row {
                status,
                enabled,
                last_error,
                acknowledged,
                notice_sequence,
                delivered_sequence,
                principal,
                grants,
            },
        )
    }

    /// The `status` of user `id`.
    pub(super) async fn user_status(&self, id: Uuid) -> String {
        let mut admin = self.h.tdb.admin().await;
        sqlx::query_scalar("SELECT status FROM platform_user WHERE id = $1")
            .bind(id)
            .fetch_one(&mut admin)
            .await
            .unwrap()
    }

    /// The lifecycle notices the module received, oldest first.
    fn notices(&self) -> Vec<Notice> {
        self.module
            .requests()
            .into_iter()
            .filter(|seen| seen.target() == "/lifecycle")
            .map(|seen| Notice {
                body: serde_json::from_slice(&seen.body).unwrap(),
                token: seen.header("kn-access-token"),
                key: seen.header("idempotency-key"),
            })
            .collect()
    }

    /// `(tenant_module_notice rows, queued notice jobs)` of tenant `b`.
    pub(super) async fn queued(&self) -> (i64, i64) {
        let rows = self
            .h
            .count(
                "SELECT count(*) FROM tenant_module_notice WHERE tenant_id = $1",
                &self.h.b,
            )
            .await;
        let jobs = self
            .h
            .count(
                "SELECT count(*) FROM job_queue WHERE tenant_id = $1 AND kind = 'modules.lifecycle-notice'",
                &self.h.b,
            )
            .await;
        (rows, jobs)
    }
}

#[derive(Debug)]
pub(super) struct Row {
    pub(super) status: String,
    pub(super) enabled: bool,
    last_error: Option<Value>,
    acknowledged: Option<String>,
    notice_sequence: i32,
    delivered_sequence: i32,
    pub(super) principal: Uuid,
    grants: Value,
}

#[derive(Debug)]
struct Notice {
    body: Value,
    token: Option<String>,
    key: Option<String>,
}

pub(super) fn install_of(version: &str) -> Value {
    json!({ "operation": "install", "moduleVersion": version })
}

pub(super) fn upgrade_of(install: Uuid, version: &str) -> Value {
    json!({ "operation": "upgrade", "tenantModule": install, "moduleVersion": version })
}

pub(super) fn uninstall_of(install: Uuid, remove_data: bool) -> Value {
    json!({ "operation": "uninstall", "tenantModule": install, "removeData": remove_data })
}

/// Annex A's request body of `kind` for `planned`.
fn request_body(kind: &str, planned: &Value, digest: Option<&str>, destructive: bool) -> Value {
    let mut attributes = json!({ "operation": planned["operation"] });
    if let Some(remove) = planned.get("removeData") {
        attributes["removeData"] = remove.clone();
    }
    if let Some(digest) = digest {
        attributes["planDigest"] = json!(digest);
        attributes["allowDestructive"] = json!(destructive);
    }
    let mut relationships = serde_json::Map::new();
    if let Some(version) = planned.get("moduleVersion") {
        relationships.insert(
            "moduleVersion".into(),
            json!({ "data": { "type": VERSIONS, "id": version } }),
        );
    }
    if let Some(install) = planned.get("tenantModule") {
        relationships.insert(
            "tenantModule".into(),
            json!({ "data": { "type": INSTALLS, "id": install } }),
        );
    }
    json!({ "data": { "type": kind, "attributes": attributes, "relationships": relationships } })
}

/// The audit events of `tenant` of `event_type`, once `expected` arrived (15 s at most).
async fn audited(h: &Harness, tenant: &T, event_type: &str, expected: usize) -> Vec<Value> {
    let mut admin = h.tdb.admin().await;
    let mut details = Vec::new();
    for _ in 0..150 {
        details = sqlx::query_scalar(
            "SELECT details FROM audit_event WHERE tenant_id = $1 AND event_type = $2 ORDER BY occurred_at, id",
        )
        .bind(tenant.uuid())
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

fn module_with_collection<'a>(id: &'a str, version: &'a str, collection: &str, permission: &str) -> Version<'a> {
    Version {
        id,
        version,
        files: vec![
            records("collections", json!([collection_row(collection, "Invoices")])),
            records("permissions", json!([permission_row(permission)])),
        ],
        permissions: json!({ "system": [permission], "objects": [{ "collection": collection, "actions": ["read", "create"] }] }),
    }
}

/// What an install writes; the outbox's rows are counted by [`emitted_since`], since its relay
/// deletes the published ones.
const COUNTED: [&str; 8] = [
    "SELECT count(*) FROM tenant_module WHERE tenant_id = $1",
    "SELECT count(*) FROM tenant_module_apply WHERE tenant_id = $1",
    "SELECT count(*) FROM tenant_module_notice WHERE tenant_id = $1",
    "SELECT count(*) FROM job_queue WHERE tenant_id = $1 AND kind = 'modules.lifecycle-notice'",
    "SELECT count(*) FROM record_version WHERE tenant_id = $1",
    "SELECT count(*) FROM package_resource WHERE tenant_id = $1",
    "SELECT count(*) FROM collection WHERE tenant_id = $1",
    "SELECT count(*) FROM platform_user WHERE tenant_id = $1",
];

async fn counts(h: &Harness, tenant: &T) -> Vec<i64> {
    let mut all = Vec::new();
    for sql in COUNTED {
        all.push(h.count(sql, tenant).await);
    }
    all
}

/// The next `kn.config.tenant-modules.changed` event of `subscriber`, within 10 s.
async fn next_change(subscriber: &mut async_nats::Subscriber) -> Value {
    let message = tokio::time::timeout(Duration::from_secs(10), subscriber.next())
        .await
        .expect("a config event within 10 s")
        .unwrap();
    serde_json::from_slice(&message.payload).unwrap()
}

/// `(collection, change_type, change_source, changed_by)` of every history row apply `apply`
/// wrote.
async fn history_of(h: &Harness, apply: Uuid) -> Vec<(String, String, String, Option<Uuid>)> {
    let mut admin = h.tdb.admin().await;
    sqlx::query_as(
        "SELECT c.name, v.change_type, v.change_source, v.changed_by FROM record_version v \
         JOIN collection c ON c.tenant_id = v.tenant_id AND c.id = v.collection_id \
         WHERE v.tenant_id = $1 AND v.apply_id = $2 ORDER BY c.name",
    )
    .bind(h.b.uuid())
    .bind(apply)
    .fetch_all(&mut admin)
    .await
    .unwrap()
}

/// Tenant `b`'s data schema.
async fn data_schema(h: &Harness) -> String {
    let mut admin = h.tdb.admin().await;
    sqlx::query_scalar("SELECT data_schema FROM tenant WHERE id = $1")
        .bind(h.b.uuid())
        .fetch_one(&mut admin)
        .await
        .unwrap()
}

/// The database's clock, as text.
async fn database_now(h: &Harness) -> String {
    let mut admin = h.tdb.admin().await;
    sqlx::query_scalar("SELECT clock_timestamp()::text")
        .fetch_one(&mut admin)
        .await
        .unwrap()
}

/// The outbox rows of `tenant` written since `since`.
async fn emitted_since(h: &Harness, tenant: &T, since: &str) -> i64 {
    let mut admin = h.tdb.admin().await;
    sqlx::query_scalar("SELECT count(*) FROM outbox WHERE tenant_id = $1 AND created_at >= $2::text::timestamptz")
        .bind(tenant.uuid())
        .bind(since)
        .fetch_one(&mut admin)
        .await
        .unwrap()
}

/// C2: a plan answers `200` with its digest as its id, `Cache-Control: private, no-store`, and
/// writes nothing: no install, apply, notice, job, outbox, history, provenance, collection or user
/// row.
#[sqlx::test(migrations = false)]
async fn a_plan_writes_nothing(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let version = f
        .stored(&module_with_collection(
            "acc-plan",
            "1.0.0",
            "acc_plan_items",
            "ACC_PLAN__USE",
        ))
        .await;
    let before = counts(&f.h, &f.h.b).await;
    let since = database_now(&f.h).await;
    let body = request_body(PLANS, &install_of(&version), None, false);
    let response =
        f.h.send(
            Method::POST,
            &api_path(&f.h.b, PLANS),
            &f.h.b,
            Some(f.h.b.admin),
            Some(body),
        )
        .await;
    assert_eq!(response.headers().get("cache-control").unwrap(), "private, no-store");
    let (status, body) = read(response).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["id"], body["data"]["attributes"]["digest"]);
    let again = f.digest(&install_of(&version)).await;
    assert_eq!(body["data"]["id"], json!(again), "the same plan has the same digest");
    assert_eq!(counts(&f.h, &f.h.b).await, before);
    assert_eq!(emitted_since(&f.h, &f.h.b, &since).await, 0);
}

/// C4: core checks the session itself: an apply and an enable by PAT answer `403
/// MODULE_CONSENT_NEEDS_SESSION` and write nothing; a disable by PAT is the kill switch.
#[sqlx::test(migrations = false)]
async fn apply_and_enable_need_oidc_and_disable_admits_a_pat(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let version = f
        .stored(&module_with_collection(
            "acc-session",
            "1.0.0",
            "acc_session_items",
            "ACC_SESSION__USE",
        ))
        .await;
    let planned = install_of(&version);
    let digest = f.digest(&planned).await;
    let before = counts(&f.h, &f.h.b).await;
    let body = request_body(APPLIES, &planned, Some(&digest), false);
    let (status, body) = pat(
        &f.h,
        Method::POST,
        &api_path(&f.h.b, APPLIES),
        &f.h.b,
        f.h.b.admin,
        Some(body),
    )
    .await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::FORBIDDEN, "MODULE_CONSENT_NEEDS_SESSION"),
        "{body}"
    );
    assert_eq!(counts(&f.h, &f.h.b).await, before);

    let (install, _) = f.install(&version).await;
    f.settled(install).await;
    let (status, body) = f.patch_enabled(install, false, true).await;
    assert_eq!(status, StatusCode::OK, "a PAT disables: {body}");
    assert_eq!(body["data"]["attributes"]["enabled"], json!(false));
    let (status, body) = f.patch_enabled(install, true, true).await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::FORBIDDEN, "MODULE_CONSENT_NEEDS_SESSION"),
        "{body}"
    );
    let (status, body) = f.patch_enabled(install, true, false).await;
    assert_eq!(status, StatusCode::OK, "a session enables: {body}");
}

/// C7, C14–C17, C22: an install writes the package rows in the apply's transaction, each history
/// row carrying the apply's id and `APPLY`, user types as the admin and `moduleWrite: host` types
/// as the module host (no person); provenance names `module:<id>`, the version and a hash; the
/// principal is a `SERVICE` user holding the consented grants; the `installed` notice is enqueued
/// in the same transaction, sent with the principal token and `Idempotency-Key: <notice id>`,
/// acknowledged, and its row and job are gone.
#[sqlx::test(migrations = false)]
async fn an_install_writes_package_principal_history_and_one_notice(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let version = f
        .stored(&module_with_collection(
            "acc-install",
            "1.0.0",
            "acc_install_items",
            "ACC_INSTALL__USE",
        ))
        .await;
    let (install, apply) = f.install(&version).await;
    let row = f.settled(install).await;
    assert_eq!(row.status, "active", "{row:?}");
    assert_eq!(row.acknowledged.as_deref(), Some("1.0.0"));
    assert_eq!((row.notice_sequence, row.delivered_sequence), (1, 1));
    assert!(row.last_error.is_none());
    assert_eq!(
        row.grants["system"],
        json!(["ACC_INSTALL__USE", "API_ACCESS"]),
        "{:?}",
        row.grants
    );
    assert_eq!(
        row.grants["objects"],
        json!([{ "collection": "acc_install_items", "actions": ["read", "create"] }])
    );
    assert_eq!(f.user_status(row.principal).await, "ACTIVE");
    let mut admin = f.h.tdb.admin().await;
    let user_type: String = sqlx::query_scalar("SELECT user_type FROM platform_user WHERE id = $1")
        .bind(row.principal)
        .fetch_one(&mut admin)
        .await
        .unwrap();
    assert_eq!(user_type, "SERVICE");

    // History: every row the apply wrote carries its id; the collection as the admin, the
    // permission (a host type) as no person, and the collection's audit fields as their
    // definitions writer (kn-core `collections.rs`), as in any config apply.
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
    assert!(!history.is_empty());
    for (collection, source, by) in &history {
        assert_eq!(source, "APPLY", "{collection}");
        match collection.as_str() {
            "permissions" => assert_eq!(*by, None, "a host type is written as the module host"),
            "fields" => assert_eq!(*by, None, "audit fields are the definitions writer's"),
            _ => assert_eq!(*by, Some(f.h.b.admin), "{collection} is written as the admin"),
        }
    }
    assert!(history.iter().any(|(c, _, _)| c == "collections"), "{history:?}");
    assert!(history.iter().any(|(c, _, _)| c == "permissions"), "{history:?}");

    // Provenance.
    let provenance: Vec<(String, String, String, Option<String>, String)> = sqlx::query_as(
        "SELECT resource_type, natural_key, ownership, content_hash, package_version FROM package_resource \
         WHERE tenant_id = $1 AND package_key = 'module:acc-install' ORDER BY resource_type",
    )
    .bind(f.h.b.uuid())
    .fetch_all(&mut admin)
    .await
    .unwrap();
    assert_eq!(provenance.len(), 2, "{provenance:?}");
    for (kind, key, ownership, hash, version) in &provenance {
        assert_eq!(ownership, "CREATED", "{kind} {key}");
        assert_eq!(version, "1.0.0");
        assert!(hash.as_ref().is_some_and(|h| !h.is_empty()), "{kind} {key}");
    }

    // The notice.
    let notices = f.notices();
    assert_eq!(notices.len(), 1, "{notices:?}");
    let notice = &notices[0];
    assert_eq!(notice.body["event"], "installed");
    assert_eq!(notice.body["sequence"], 1);
    assert_eq!(notice.body["installId"], json!(install));
    assert_eq!(notice.body["tenantId"], json!(f.h.b.uuid()));
    assert_eq!(notice.body["moduleId"], "acc-install");
    assert_eq!(notice.body["version"], "1.0.0");
    assert_eq!(notice.body["enabled"], true);
    let keys: Vec<&String> = notice.body.as_object().unwrap().keys().collect();
    assert_eq!(keys.len(), 10, "Annex C's members only: {keys:?}");
    assert_eq!(
        notice.token.as_deref(),
        Some(TOKEN_CANARY),
        "installed carries the token"
    );
    assert_eq!(notice.key.as_deref(), notice.body["noticeId"].as_str());
    assert_eq!(f.queued().await, (0, 0));
}

/// C14, C30: the apply recomputes under the locks: a digest that no longer matches is
/// `PLAN_STALE` with the current digest, a second install of the module is
/// `MODULE_ALREADY_INSTALLED`, and two concurrent applies of one plan install once.
#[sqlx::test(migrations = false)]
async fn applies_recompute_under_the_locks_and_install_once(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let version = f
        .stored(&module_with_collection(
            "acc-race",
            "1.0.0",
            "acc_race_items",
            "ACC_RACE__USE",
        ))
        .await;
    let planned = install_of(&version);
    let digest = f.digest(&planned).await;
    let wrong = "0".repeat(64);
    let (status, body) = f.apply(&planned, &wrong, false).await;
    assert_eq!((status, code(&body)), (StatusCode::CONFLICT, "PLAN_STALE"), "{body}");
    assert_eq!(body["errors"][0]["meta"]["currentPlanDigest"], json!(digest));

    let (first, second) = tokio::join!(f.apply(&planned, &digest, false), f.apply(&planned, &digest, false));
    let mut statuses = [first.0, second.0];
    statuses.sort();
    assert_eq!(
        statuses,
        [StatusCode::CREATED, StatusCode::CONFLICT],
        "{first:?} {second:?}"
    );
    // The loser serializes behind the winner on the tenant guard, waits for the tenant's
    // authorization at the winner's revision, and recomputes: the module is installed.
    let refused = if first.0 == StatusCode::CREATED { second } else { first };
    assert_eq!(code(&refused.1), "MODULE_ALREADY_INSTALLED", "{}", refused.1);
    assert_eq!(
        f.h.count("SELECT count(*) FROM tenant_module WHERE tenant_id = $1", &f.h.b)
            .await,
        1
    );
    let (status, body) = f.plan(&planned).await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::CONFLICT, "MODULE_ALREADY_INSTALLED"),
        "{body}"
    );
    assert!(body["errors"][0]["meta"]["tenantModule"].is_string(), "{body}");

    // C31: a refused apply is audited best effort.
    let refused = audited(&f.h, &f.h.b, "tenant-module.apply-refused", 1).await;
    assert!(!refused.is_empty());
}

/// C21, C22: a refused `installed` notice (a `4xx` other than 408, 425 and 429) fails the install:
/// `lastError` names `MODULE_NOTICE_REFUSED` with the status, the principal is suspended, and
/// `tenant-module.failed` is audited. The notice is sent once.
#[sqlx::test(migrations = false)]
async fn a_refused_installed_notice_fails_the_install(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    f.module.answer(Answer {
        status: 400,
        ..Answer::ok("{}")
    });
    let version = f
        .stored(&module_with_collection(
            "acc-refuse",
            "1.0.0",
            "acc_refuse_items",
            "ACC_REFUSE__USE",
        ))
        .await;
    let (install, _) = f.install(&version).await;
    let row = f.settled(install).await;
    assert_eq!(row.status, "failed", "{row:?}");
    let error = row.last_error.unwrap();
    assert_eq!(error["code"], "MODULE_NOTICE_REFUSED", "{error}");
    assert_eq!(error["meta"]["status"], 400, "{error}");
    assert!(row.acknowledged.is_none());
    assert_eq!(f.user_status(row.principal).await, "INACTIVE");
    assert_eq!(f.notices().len(), 1);
    assert_eq!(audited(&f.h, &f.h.b, "tenant-module.failed", 1).await.len(), 1);
    assert_eq!(f.queued().await, (0, 0));
}

/// C22: a transient answer (`503`) is retried with the same `Idempotency-Key` until
/// `modules.notices.max-attempts`, then the notice is undelivered and the install fails with
/// `MODULE_NOTICE_UNDELIVERED`.
#[sqlx::test(migrations = false)]
async fn transient_answers_retry_until_max_attempts(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[("modules.notices.max-attempts", "2")]).await;
    f.module.answer(Answer {
        status: 503,
        ..Answer::ok("{}")
    });
    let version = f
        .stored(&module_with_collection(
            "acc-retry",
            "1.0.0",
            "acc_retry_items",
            "ACC_RETRY__USE",
        ))
        .await;
    let (install, _) = f.install(&version).await;
    let row = f.settled(install).await;
    assert_eq!(row.status, "failed", "{row:?}");
    assert_eq!(row.last_error.unwrap()["code"], "MODULE_NOTICE_UNDELIVERED");
    let notices = f.notices();
    assert_eq!(notices.len(), 2, "{notices:?}");
    assert_eq!(notices[0].key, notices[1].key, "a retry repeats the key");
    assert_eq!(f.queued().await, (0, 0));
}

/// C22, C23: a disable suspends the principal at once and sends `disabled` without a token; an
/// enable resumes it and sends `enabled` with the token; the sequence rises with each notice, one
/// job per install at a time, and the ack never touches `enabled`.
#[sqlx::test(migrations = false)]
async fn disable_and_enable_send_their_notices_in_order(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let version = f
        .stored(&module_with_collection(
            "acc-toggle",
            "1.0.0",
            "acc_toggle_items",
            "ACC_TOGGLE__USE",
        ))
        .await;
    let mut changes =
        f.h.nats
            .client()
            .subscribe(format!("kn.config.tenant-modules.changed.{}", f.h.b.uuid()))
            .await
            .unwrap();
    let (install, _) = f.install(&version).await;
    let row = f.settled(install).await;
    let principal = row.principal;
    // C19: the apply and the settle that sets `acknowledgedVersion` each emit the config event.
    let first = next_change(&mut changes).await;
    assert_eq!(first["payload"]["recordId"], json!(install), "{first}");
    assert_eq!(first["payload"]["change"], "created", "{first}");
    next_change(&mut changes).await;

    let (status, body) = f.patch_enabled(install, false, false).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let disabled = next_change(&mut changes).await;
    assert_eq!(disabled["payload"]["changedFields"], json!(["enabled"]), "{disabled}");
    assert_eq!(
        f.user_status(principal).await,
        "INACTIVE",
        "suspended in the disable's commit"
    );
    let row = f.settled(install).await;
    assert_eq!((row.status.as_str(), row.enabled), ("disabled", false));

    let (status, body) = f.patch_enabled(install, true, false).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let enabled = next_change(&mut changes).await;
    assert_eq!(enabled["payload"]["changedFields"], json!(["enabled"]), "{enabled}");
    let row = f.settled(install).await;
    assert_eq!((row.status.as_str(), row.enabled), ("active", true), "{row:?}");
    assert_eq!(f.user_status(principal).await, "ACTIVE");
    // Enabling an active install changes nothing and sends nothing.
    let (status, body) = f.patch_enabled(install, true, false).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(f.settled(install).await.notice_sequence, row.notice_sequence);

    let notices = f.notices();
    let events: Vec<(&str, i64, bool)> = notices
        .iter()
        .map(|n| {
            (
                n.body["event"].as_str().unwrap(),
                n.body["sequence"].as_i64().unwrap(),
                n.token.is_some(),
            )
        })
        .collect();
    assert_eq!(
        events,
        [("installed", 1, true), ("disabled", 2, false), ("enabled", 3, true)]
    );
    assert_eq!(f.queued().await, (0, 0));
    assert_eq!(audited(&f.h, &f.h.b, "tenant-module.disabled", 1).await.len(), 1);
    assert_eq!(audited(&f.h, &f.h.b, "tenant-module.enabled", 1).await.len(), 1);
}

/// C17, C24, C25: an upgrade that asks for more is a widening the admin consents to again; the
/// grants change in the apply's transaction, and `upgraded` is sent with `fromVersion` and the
/// token.
#[sqlx::test(migrations = false)]
async fn an_upgrade_widens_and_sets_the_grants(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let one = f
        .stored(&module_with_collection(
            "acc-upgrade",
            "1.0.0",
            "acc_upgrade_items",
            "ACC_UPGRADE__USE",
        ))
        .await;
    let (install, _) = f.install(&one).await;
    f.settled(install).await;
    let mut wider = module_with_collection("acc-upgrade", "1.1.0", "acc_upgrade_items", "ACC_UPGRADE__USE");
    wider.permissions = json!({
        "system": ["ACC_UPGRADE__USE"],
        "objects": [{ "collection": "acc_upgrade_items", "actions": ["read", "create", "edit"] }]
    });
    let two = f.stored(&wider).await;
    let planned = upgrade_of(install, &two);
    let (status, plan) = f.plan(&planned).await;
    assert_eq!(status, StatusCode::OK, "{plan}");
    let widened = plan["data"]["attributes"]["consent"]["widened"].as_array().unwrap();
    assert!(widened.iter().any(|w| w["kind"] == "object"), "{plan}");
    let applied = f.applied(&planned, false).await;
    assert_eq!(applied["data"]["attributes"]["fromVersion"], "1.0.0");
    assert_eq!(applied["data"]["attributes"]["toVersion"], "1.1.0");
    let row = f.settled(install).await;
    assert_eq!(
        row.grants["objects"],
        json!([{ "collection": "acc_upgrade_items", "actions": ["read", "create", "edit"] }])
    );
    assert_eq!(row.acknowledged.as_deref(), Some("1.1.0"));
    let upgraded = f.notices().into_iter().find(|n| n.body["event"] == "upgraded").unwrap();
    assert_eq!(upgraded.body["fromVersion"], "1.0.0");
    assert_eq!(upgraded.token.as_deref(), Some(TOKEN_CANARY));
    assert_eq!(audited(&f.h, &f.h.b, "tenant-module.upgraded", 1).await.len(), 1);
}

/// C26, C27, C29: a version an install uses cannot be deleted; the uninstall deletes the install
/// and its own rows, clears and retires the principal, keeps the consent record, and sends
/// `uninstalled` without a token; the version can then be deleted.
#[sqlx::test(migrations = false)]
async fn an_uninstall_retires_the_principal_and_frees_the_version(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let version = f
        .stored(&module_with_collection(
            "acc-remove",
            "1.0.0",
            "acc_remove_items",
            "ACC_REMOVE__USE",
        ))
        .await;
    let (install, apply) = f.install(&version).await;
    let row = f.settled(install).await;
    let item = format!("{}/{version}", api_path(&f.h.b, VERSIONS));
    let (status, body) = f.h.call(Method::DELETE, &item, &f.h.b, Some(f.h.b.admin), None).await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::CONFLICT, "MODULE_VERSION_IN_USE"),
        "{body}"
    );
    assert_eq!(body["errors"][0]["meta"]["tenantModule"], json!(install));
    // A version, an install and an apply are served and reached by their wire ids alone (kn-dev
    // spec p10/09 R14, R21, R26).
    for (collection, prefix, id) in [
        (VERSIONS, "mvr", version.parse().unwrap()),
        ("tenant-modules", "tmo", install),
        ("tenant-module-applies", "tma", apply),
    ] {
        let wired = kn_wire_id::encode(kn_wire_id::Prefix::parse(prefix).unwrap(), id);
        let path = |id: &str| format!("{}/{id}", api_path(&f.h.b, collection));
        let (status, body) = raw(&f.h, &path(&wired), &f.h.b, f.h.b.admin).await;
        assert_eq!(status, StatusCode::OK, "{collection}: {body}");
        assert_eq!(body["data"]["id"], json!(wired), "{collection}");
        assert!(
            body["data"]["links"]["self"].as_str().unwrap().ends_with(&wired),
            "{body}"
        );
        let (status, body) = raw(&f.h, &path(&id.to_string()), &f.h.b, f.h.b.admin).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{collection}: {body}");
    }

    let applied = f.applied(&uninstall_of(install, true), true).await;
    assert_eq!(applied["data"]["attributes"]["operation"], "uninstall");
    assert!(f.row(install).await.is_none());
    // C29: each removal is written as its type's writer, with the uninstall's apply id.
    let removals = history_of(&f.h, resource_id(&applied).parse().unwrap()).await;
    for (collection, change, source, by) in &removals {
        assert_eq!((change.as_str(), source.as_str()), ("DELETED", "APPLY"), "{collection}");
        match collection.as_str() {
            "collections" => assert_eq!(*by, Some(f.h.b.admin), "a user type as the admin"),
            "permissions" => assert_eq!(*by, None, "a host type as the module host"),
            _ => {}
        }
    }
    for kind in ["collections", "permissions"] {
        assert!(removals.iter().any(|(c, ..)| c == kind), "{kind}: {removals:?}");
    }
    assert_eq!(f.user_status(row.principal).await, "INACTIVE");
    let mut admin = f.h.tdb.admin().await;
    let grants: Vec<String> = sqlx::query_scalar(
        "SELECT p.permission_name FROM profile_system_permission p JOIN platform_user u \
         ON u.tenant_id = p.tenant_id AND u.profile_id = p.profile_id WHERE u.id = $1 \
         ORDER BY p.permission_name",
    )
    .bind(row.principal)
    .fetch_all(&mut admin)
    .await
    .unwrap();
    assert_eq!(grants, ["API_ACCESS"], "the grants are cleared to spec p4/02's floor");
    assert_eq!(
        f.h.count(
            "SELECT count(*) FROM package_resource WHERE tenant_id = $1 AND package_key = 'module:acc-remove'",
            &f.h.b
        )
        .await,
        0
    );
    assert_eq!(
        f.h.count("SELECT count(*) FROM tenant_module_apply WHERE tenant_id = $1", &f.h.b)
            .await,
        2,
        "consent records are kept"
    );
    let first = resource_id(
        &f.h.get(&format!("{}/{apply}", api_path(&f.h.b, APPLIES)), &f.h.b, f.h.b.admin)
            .await
            .1,
    );
    assert_eq!(first, apply.to_string());
    for _ in 0..150 {
        if f.notices().iter().any(|n| n.body["event"] == "uninstalled") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let uninstalled = f
        .notices()
        .into_iter()
        .find(|n| n.body["event"] == "uninstalled")
        .unwrap();
    assert_eq!(uninstalled.token, None, "a retired principal has no token");
    assert_eq!(uninstalled.body["removeData"], true);
    let (status, body) = f.h.call(Method::DELETE, &item, &f.h.b, Some(f.h.b.admin), None).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    assert_eq!(audited(&f.h, &f.h.b, "tenant-module.uninstalled", 1).await.len(), 1);
}

/// C27: without `removeData`, an uninstall still removes the rows the tenant did not edit and that
/// hold no data: an empty collection, and the module's permission with the principal's grant of
/// it as a cascade member.
#[sqlx::test(migrations = false)]
async fn an_uninstall_keeping_data_removes_an_empty_collection_and_the_permission(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let f = Fixture::new(pool, connect, &[]).await;
    let mut version = module_with_collection("acc-keep", "1.0.0", "acc_keep_items", "ACC_KEEP__USE");
    version.permissions = json!({
        "system": ["ACC_KEEP__USE"],
        "objects": [{ "collection": "acc_keep_items", "actions": ["read"] }]
    });
    let version = f.stored(&version).await;
    let (install, _) = f.install(&version).await;
    f.settled(install).await;

    let planned = uninstall_of(install, false);
    let (status, plan) = f.plan(&planned).await;
    assert_eq!(status, StatusCode::OK, "{plan}");
    f.applied(&planned, true).await;
    assert!(f.row(install).await.is_none());
    assert_eq!(
        f.h.count(
            "SELECT count(*) FROM collection WHERE tenant_id = $1 AND name = 'acc_keep_items'",
            &f.h.b
        )
        .await,
        0,
        "{plan}"
    );
    assert_eq!(
        f.h.count(
            "SELECT count(*) FROM permission WHERE tenant_id = $1 AND name = 'ACC_KEEP__USE'",
            &f.h.b
        )
        .await,
        0,
        "{plan}"
    );
}

/// C20: `quota.module-installs` bounds the installs a tenant holds.
#[sqlx::test(migrations = false)]
async fn module_installs_quota(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[("quota.module-installs", "1")]).await;
    let one = f
        .stored(&module_with_collection(
            "acc-quota-one",
            "1.0.0",
            "acc_quota_one",
            "ACC_QUOTA_ONE__USE",
        ))
        .await;
    let two = f
        .stored(&module_with_collection(
            "acc-quota-two",
            "1.0.0",
            "acc_quota_two",
            "ACC_QUOTA_TWO__USE",
        ))
        .await;
    f.install(&one).await;
    let (status, plan) = f.plan(&install_of(&two)).await;
    assert_eq!(status, StatusCode::OK, "{plan}");
    let digest = plan["data"]["id"].as_str().unwrap().to_owned();
    let (status, body) = f.apply(&install_of(&two), &digest, false).await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::CONFLICT, "QUOTA_EXCEEDED"),
        "{body}"
    );
    assert_eq!(
        f.h.count("SELECT count(*) FROM tenant_module WHERE tenant_id = $1", &f.h.b)
            .await,
        1
    );
}

/// C1: one install per module, exactly one version column, both version keys `ON DELETE
/// RESTRICT`, a required and unique principal, and `status` a stored generated column.
#[sqlx::test(migrations = false)]
async fn the_install_table_holds_its_invariants(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let mut admin = f.h.tdb.admin().await;
    let unique: Vec<String> = sqlx::query_scalar(
        "SELECT pg_get_indexdef(indexrelid) FROM pg_index \
         WHERE indrelid = 'tenant_module'::regclass AND indisunique",
    )
    .fetch_all(&mut admin)
    .await
    .unwrap();
    assert!(
        unique.iter().any(|d| d.ends_with("(tenant_id, module_id)")),
        "{unique:?}"
    );
    assert!(unique.iter().any(|d| d.contains("principal_id")), "{unique:?}");
    let keys: Vec<(String, String)> = sqlx::query_as(
        "SELECT confrelid::regclass::text, confdeltype::text FROM pg_constraint \
         WHERE conrelid = 'tenant_module'::regclass AND contype = 'f' ORDER BY 1",
    )
    .fetch_all(&mut admin)
    .await
    .unwrap();
    for table in ["module_version", "tenant_module_version"] {
        assert!(
            keys.iter().any(|(t, action)| t == table && action == "r"),
            "{table} restricts: {keys:?}"
        );
    }
    let checks: Vec<String> = sqlx::query_scalar(
        "SELECT pg_get_constraintdef(oid) FROM pg_constraint \
         WHERE conrelid = 'tenant_module'::regclass AND contype = 'c'",
    )
    .fetch_all(&mut admin)
    .await
    .unwrap();
    assert!(
        checks
            .iter()
            .any(|c| c.contains("tenant_module_version_id") && c.contains("module_version_id")),
        "exactly one version column: {checks:?}"
    );
    let (not_null, generated): (bool, String) = sqlx::query_as(
        "SELECT (SELECT attnotnull FROM pg_attribute WHERE attrelid = 'tenant_module'::regclass \
         AND attname = 'principal_id'), (SELECT attgenerated::text FROM pg_attribute \
         WHERE attrelid = 'tenant_module'::regclass AND attname = 'status')",
    )
    .fetch_one(&mut admin)
    .await
    .unwrap();
    assert!(not_null);
    assert_eq!(generated, "s");
}

/// C14: the apply is one transaction. A failure at its last write (the notice) leaves no
/// package row, table, principal, install, provenance, apply, history or job, and the same plan
/// applies once the failure is gone.
#[sqlx::test(migrations = false)]
async fn a_late_failure_rolls_the_whole_apply_back(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let version = f
        .stored(&module_with_collection(
            "acc-atomic",
            "1.0.0",
            "acc_atomic_items",
            "ACC_ATOMIC__USE",
        ))
        .await;
    let planned = install_of(&version);
    let digest = f.digest(&planned).await;
    let before = counts(&f.h, &f.h.b).await;
    let mut admin = f.h.tdb.admin().await;
    for statement in [
        "CREATE FUNCTION kn_test_refuse_notice() RETURNS trigger LANGUAGE plpgsql \
         AS $$ BEGIN RAISE EXCEPTION 'injected at the last write'; END $$",
        "CREATE TRIGGER kn_test_refuse_notice BEFORE INSERT ON tenant_module_notice \
         FOR EACH ROW EXECUTE FUNCTION kn_test_refuse_notice()",
    ] {
        sqlx::query(statement).execute(&mut admin).await.unwrap();
    }
    let (status, body) = f.apply(&planned, &digest, false).await;
    assert!(status.is_server_error(), "{status} {body}");
    assert_eq!(counts(&f.h, &f.h.b).await, before, "nothing stayed");
    let schema = data_schema(&f.h).await;
    let table: Option<String> = sqlx::query_scalar("SELECT to_regclass(quote_ident($1) || '.acc_atomic_items')::text")
        .bind(&schema)
        .fetch_one(&mut admin)
        .await
        .unwrap();
    assert_eq!(table, None, "the table's DDL rolled back too");

    sqlx::query("DROP TRIGGER kn_test_refuse_notice ON tenant_module_notice")
        .execute(&mut admin)
        .await
        .unwrap();
    let (status, body) = f.apply(&planned, &digest, false).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}

/// C14 (3), C23: an apply waits for the tenant guard at most `config.apply.lock-timeout-ms`, then
/// answers `503 SCHEMA_BUSY`; a disable takes the same guard before the install row under the same
/// limit, so it answers the same and changes nothing; both go through once the guard is free.
#[sqlx::test(migrations = false)]
async fn a_held_tenant_guard_bounds_the_apply_and_the_toggle(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[("config.apply.lock-timeout-ms", "300")]).await;
    let one = f
        .stored(&module_with_collection(
            "acc-guard-one",
            "1.0.0",
            "acc_guard_one",
            "ACC_GUARD_ONE__USE",
        ))
        .await;
    let two = f
        .stored(&module_with_collection(
            "acc-guard-two",
            "1.0.0",
            "acc_guard_two",
            "ACC_GUARD_TWO__USE",
        ))
        .await;
    let (install, _) = f.install(&one).await;
    f.settled(install).await;
    let planned = install_of(&two);
    let digest = f.digest(&planned).await;

    // A guard that conflicts with every writer's: an apply's and a toggle's `ROW EXCLUSIVE`.
    let scope = f.h.scope(&f.h.b).await;
    let mut holder =
        f.h.db
            .begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    holder
        .export_write_guard(kn_db::ExportGuardMode::AccessExclusive)
        .await
        .unwrap();
    let started = tokio::time::Instant::now();
    let (status, body) = f.apply(&planned, &digest, false).await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::SERVICE_UNAVAILABLE, "SCHEMA_BUSY"),
        "{body}"
    );
    assert!(started.elapsed() < Duration::from_secs(5), "{:?}", started.elapsed());
    let started = tokio::time::Instant::now();
    let (status, body) = f.patch_enabled(install, false, false).await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::SERVICE_UNAVAILABLE, "SCHEMA_BUSY"),
        "{body}"
    );
    assert!(started.elapsed() < Duration::from_secs(5), "{:?}", started.elapsed());
    assert!(
        f.row(install).await.unwrap().enabled,
        "the disable waited and changed nothing"
    );

    holder.rollback().await.unwrap();
    let (status, body) = f.patch_enabled(install, false, false).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = f.apply(&planned, &digest, false).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}

/// Kn-dev spec p4/04, on this file's fixture: settings, the breaker and the health check; the
/// action calls and module tasks; the job calls; the credential reads.
mod action_calls;
mod credential_reads;
/// Kn-dev spec p4/05: the install's subscriptions, its event types and its dead letters.
mod deliveries;
pub(crate) mod direct_actions;
mod invocation;
mod job_calls;
/// Kn-dev spec p4/07: the port broker.
mod port_calls;
mod publish;
mod subscriptions;
/// Kn-dev spec p6/06 C15: a view's `module` invoke of a direct action.
mod view_actions;

/// Kn-dev spec p6/02 C4 (Craig, 2026-12-13): a permission a module's package owns is the tenant's
/// to grant, on a built-in profile too, so the System Administrator can hold it and give it to a
/// connected app; a core permission on a built-in profile stays fixed.
#[sqlx::test(migrations = false)]
async fn a_module_permission_is_granted_on_a_built_in_profile(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let version = f
        .stored(&Version {
            id: "acc-held",
            version: "1.0.0",
            files: vec![records("permissions", json!([permission_row("ACC_HELD__INGEST")]))],
            permissions: json!({ "system": [] }),
        })
        .await;
    let applied = f.applied(&install_of(&version), false).await;
    let install: Uuid = applied["data"]["relationships"]["tenantModule"]["data"]["id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    assert_eq!(f.settled(install).await.status, "active");

    let builtin = f.h.profile(&f.h.b, "System Administrator").await.to_string();
    let grant = |name: &str| json!({"profileId": builtin, "permissionName": name});
    let (status, body) =
        f.h.post(
            &f.h.b,
            f.h.b.admin,
            "profile-system-permissions",
            grant("ACC_HELD__INGEST"),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let granted = resource_id(&body);
    let (status, body) =
        f.h.post(
            &f.h.b,
            f.h.b.admin,
            "profile-system-permissions",
            grant("VIEW_ALL_DATA"),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    let (status, body) =
        f.h.delete(&f.h.b, f.h.b.admin, "profile-system-permissions", &granted)
            .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
}

/// Kn-dev spec p6/02 C7b: the owner scope of a collection a module's package created does not
/// narrow that module's install principal: it reads the rows other users own, under its consented
/// read grant, while an `ALL` scope still holds for everyone else without an exemption.
#[sqlx::test(migrations = false)]
async fn a_module_principal_reads_every_row_of_its_owner_scoped_collection(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let f = Fixture::new(pool, connect, &[]).await;
    let mut owned = collection_row("acc_kept_notes", "Kept notes");
    owned["ownerField"] = json!("member");
    owned["ownerScope"] = json!("ALL");
    owned["ownerScopeReads"] = json!(true);
    let member = json!({ "collectionId": "acc_kept_notes", "name": "member", "fieldType": "LOOKUP",
        "displayName": "Member", "referenceCollectionId": "users" });
    // A second owned collection that references the first, as kn-alerting's alerts name a watch.
    let mut marks = collection_row("acc_kept_marks", "Kept marks");
    marks["ownerField"] = json!("member");
    marks["ownerScope"] = json!("ALL");
    marks["ownerScopeReads"] = json!(true);
    let marks_member = json!({ "collectionId": "acc_kept_marks", "name": "member", "fieldType": "LOOKUP",
        "displayName": "Member", "referenceCollectionId": "users" });
    // Required, so spec p2/25 C24 asks for the target in the writer's edit scope: the module
    // holds only read on notes, as kn-alerting holds only read on watches.
    let marks_note = json!({ "collectionId": "acc_kept_marks", "name": "note", "fieldType": "LOOKUP",
        "displayName": "Note", "referenceCollectionId": "acc_kept_notes", "required": true });
    let version = f
        .stored(&Version {
            id: "acc-kept",
            version: "1.0.0",
            files: vec![
                records("collections", json!([owned, marks])),
                records("fields", json!([member, marks_member, marks_note])),
            ],
            permissions: json!({ "system": [], "objects": [
                { "collection": "acc_kept_notes", "actions": ["read", "create"] },
                { "collection": "acc_kept_marks", "actions": ["read", "create"] }] }),
        })
        .await;
    // Owner scope is an access attribute, so the plan asks for the admin's explicit allowance.
    let applied = f.applied(&install_of(&version), true).await;
    let install: Uuid = applied["data"]["relationships"]["tenantModule"]["data"]["id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    let row = f.settled(install).await;
    assert_eq!(row.status, "active", "{row:?}");

    let path = api_path(&f.h.b, "acc_kept_notes");
    let body = json!({ "data": { "type": "acc_kept_notes", "attributes": {} } });
    let mut created = (StatusCode::SERVICE_UNAVAILABLE, Value::Null);
    for _ in 0..100 {
        created =
            f.h.call(Method::POST, &path, &f.h.b, Some(f.h.b.admin), Some(body.clone()))
                .await;
        if created.0 != StatusCode::SERVICE_UNAVAILABLE {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(created.0, StatusCode::CREATED, "{}", created.1);
    let note = resource_id(&created.1);

    let (status, listed) = f.h.call(Method::GET, &path, &f.h.b, Some(row.principal), None).await;
    assert_eq!(status, StatusCode::OK, "{listed}");
    let ids: Vec<&str> = listed["data"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|resource| resource["id"].as_str())
        .collect();
    assert_eq!(ids, vec![note.as_str()], "{listed}");

    // It writes a row a member owns (kn-alerting's alert of a watch's member, C8): the owner field
    // is the body's, not stamped to the principal.
    let theirs = json!({ "data": { "type": "acc_kept_notes", "attributes": {}, "relationships": {
        "member": { "data": { "type": "users", "id": f.h.b.admin.to_string() } } } } });
    let (status, written) =
        f.h.call(Method::POST, &path, &f.h.b, Some(row.principal), Some(theirs))
            .await;
    assert_eq!(status, StatusCode::CREATED, "{written}");
    assert_eq!(
        written["data"]["relationships"]["member"]["data"]["id"],
        json!(f.h.b.admin.to_string()),
        "{written}"
    );

    // A row of its other collection that references the member's note (kn-alerting's alert of a
    // member's watch): the reference resolves, though the note is not the principal's.
    let marks_path = api_path(&f.h.b, "acc_kept_marks");
    let mark = json!({ "data": { "type": "acc_kept_marks", "attributes": {}, "relationships": {
        "member": { "data": { "type": "users", "id": f.h.b.admin.to_string() } },
        "note": { "data": { "type": "acc_kept_notes", "id": resource_id(&written) } } } } });
    let (status, marked) =
        f.h.call(Method::POST, &marks_path, &f.h.b, Some(row.principal), Some(mark))
            .await;
    assert_eq!(status, StatusCode::CREATED, "{marked}");
}

/// Kn-dev spec p4/12 C32: a module's package marks a collection `writableBy: module`. The tenant
/// admin reads it and cannot write its records or clear the mark; the loader's writer set is the
/// install's own principal profile.
#[sqlx::test(migrations = false)]
async fn a_module_mirror_collection_is_written_only_by_its_module(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let row = f.installed_mirror().await;

    // The loader's inputs: the marked collection's writers are the install's principal profile.
    let mut admin = f.h.tdb.admin().await;
    let written: Vec<(Uuid, Option<String>)> = sqlx::query_as(core_authz::loader::MODULE_WRITTEN)
        .bind(f.h.b.uuid())
        .fetch_all(&mut admin)
        .await
        .unwrap();
    let marked_id: Uuid =
        sqlx::query_scalar("SELECT id FROM collection WHERE tenant_id = $1 AND name = 'acc_mirror_items'")
            .bind(f.h.b.uuid())
            .fetch_one(&mut admin)
            .await
            .unwrap();
    assert_eq!(written, vec![(marked_id, Some("module:acc-mirror".to_owned()))]);
    let profiles: Vec<(String, Uuid)> = sqlx::query_as(core_authz::loader::MODULE_PROFILES)
        .bind(f.h.b.uuid())
        .fetch_all(&mut admin)
        .await
        .unwrap();
    let profile: Uuid = sqlx::query_scalar("SELECT profile_id FROM platform_user WHERE id = $1")
        .bind(row.principal)
        .fetch_one(&mut admin)
        .await
        .unwrap();
    assert_eq!(profiles, vec![("acc-mirror".to_owned(), profile)]);
    let owner: (Option<String>, Option<String>) =
        sqlx::query_as("SELECT owner_field, owner_scope FROM collection WHERE tenant_id = $1 AND id = $2")
            .bind(f.h.b.uuid())
            .bind(marked_id)
            .fetch_one(&mut admin)
            .await
            .unwrap();
    assert_eq!(owner, (Some("member".to_owned()), Some("PORTAL".to_owned())));
    drop(admin);

    // The tenant admin reads the mirror and writes nothing in it; the unmarked collection of the
    // same package takes the admin's write.
    let records_of = |name: &str| api_path(&f.h.b, name);
    let mut read = (StatusCode::SERVICE_UNAVAILABLE, Value::Null);
    for _ in 0..100 {
        read =
            f.h.call(
                Method::GET,
                &records_of("acc_mirror_items"),
                &f.h.b,
                Some(f.h.b.admin),
                None,
            )
            .await;
        if read.0 != StatusCode::SERVICE_UNAVAILABLE {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(read.0, StatusCode::OK, "{}", read.1);
    // What the admin is told they may do is what the gate decides.
    let (status, told) =
        f.h.call(
            Method::GET,
            &api_path(&f.h.b, "me/permissions"),
            &f.h.b,
            Some(f.h.b.admin),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{told}");
    let objects = &told["data"]["attributes"]["objectPermissions"];
    let may = |name: &str| (objects[name]["canRead"].clone(), objects[name]["canCreate"].clone());
    assert_eq!(may("acc_mirror_items"), (json!(true), json!(false)), "{objects}");
    assert_eq!(may("acc_mirror_notes"), (json!(true), json!(true)), "{objects}");
    let body = |kind: &str| json!({ "data": { "type": kind, "attributes": {} } });
    let (status, answer) =
        f.h.call(
            Method::POST,
            &records_of("acc_mirror_items"),
            &f.h.b,
            Some(f.h.b.admin),
            Some(body("acc_mirror_items")),
        )
        .await;
    assert_eq!(
        (status, code(&answer)),
        (StatusCode::FORBIDDEN, "FORBIDDEN"),
        "{answer}"
    );
    let (status, answer) =
        f.h.call(
            Method::POST,
            &records_of("acc_mirror_notes"),
            &f.h.b,
            Some(f.h.b.admin),
            Some(body("acc_mirror_notes")),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{answer}");

    // The mark is the package's: a tenant edit cannot clear it, and a tenant cannot set it.
    let collections = api_path(&f.h.b, "collections");
    let patch = |id: Uuid, value: Value| json!({ "data": { "type": "collections", "id": id, "attributes": { "writableBy": value } } });
    let (status, answer) =
        f.h.call(
            Method::PATCH,
            &format!("{collections}/{marked_id}"),
            &f.h.b,
            Some(f.h.b.admin),
            Some(patch(marked_id, Value::Null)),
        )
        .await;
    assert_eq!(
        (status, code(&answer)),
        (StatusCode::BAD_REQUEST, "WRITABLE_BY_IMMUTABLE"),
        "{answer}"
    );
    assert_eq!(
        answer["errors"][0]["source"]["pointer"], "/data/attributes/writableBy",
        "{answer}"
    );
    let mut admin = f.h.tdb.admin().await;
    let notes: Uuid =
        sqlx::query_scalar("SELECT id FROM collection WHERE tenant_id = $1 AND name = 'acc_mirror_notes'")
            .bind(f.h.b.uuid())
            .fetch_one(&mut admin)
            .await
            .unwrap();
    drop(admin);
    let (status, answer) =
        f.h.call(
            Method::PATCH,
            &format!("{collections}/{notes}"),
            &f.h.b,
            Some(f.h.b.admin),
            Some(patch(notes, json!("module"))),
        )
        .await;
    assert_eq!(
        (status, code(&answer)),
        (StatusCode::BAD_REQUEST, "WRITABLE_BY_IMMUTABLE"),
        "{answer}"
    );
}

/// Kn-dev spec p4/13 C2 and p6/05 R1: a cascade is no caller's write. The tenant admin deletes a
/// master of a module's package, and its details in a collection `writableBy: module` (which the
/// admin cannot write) go with it: `204`, never a clamp's `403` or a converging `503`.
#[sqlx::test(migrations = false)]
async fn a_master_delete_takes_its_module_written_details(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let mut threads = collection_row("acc_casc_threads", "Threads");
    threads["writableBy"] = json!("module");
    let mailbox = json!({ "collectionId": "acc_casc_threads", "name": "mailbox", "fieldType": "MASTER_DETAIL",
        "displayName": "Mailbox", "referenceCollectionId": "acc_casc_boxes", "inverseName": "threads" });
    let version = f
        .stored(&Version {
            id: "acc-casc",
            version: "1.0.0",
            files: vec![
                records(
                    "collections",
                    json!([collection_row("acc_casc_boxes", "Boxes"), threads]),
                ),
                records("fields", json!([mailbox])),
                records("permissions", json!([permission_row("ACC_CASC__USE")])),
            ],
            permissions: json!({ "system": ["ACC_CASC__USE"], "objects": [
                { "collection": "acc_casc_threads", "actions": ["read", "create", "edit", "delete"] }] }),
        })
        .await;
    // The mark is an access attribute, so the plan asks for the admin's explicit allowance.
    let applied = f.applied(&install_of(&version), true).await;
    let install: Uuid = applied["data"]["relationships"]["tenantModule"]["data"]["id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    let row = f.settled(install).await;
    assert_eq!(row.status, "active", "{row:?}");

    let records_of = |name: &str| api_path(&f.h.b, name);
    let body = json!({ "data": { "type": "acc_casc_boxes", "attributes": {} } });
    let mut created = (StatusCode::SERVICE_UNAVAILABLE, Value::Null);
    for _ in 0..100 {
        created =
            f.h.call(
                Method::POST,
                &records_of("acc_casc_boxes"),
                &f.h.b,
                Some(f.h.b.admin),
                Some(body.clone()),
            )
            .await;
        if created.0 != StatusCode::SERVICE_UNAVAILABLE {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(created.0, StatusCode::CREATED, "{}", created.1);
    let boxed = resource_id(&created.1);
    // The module's own row, written by its install's principal; the admin may not.
    let mut body = create_body("acc_casc_threads", json!({}));
    body["data"]["relationships"] = json!({ "mailbox": {"data": {"type": "acc_casc_boxes", "id": boxed}} });
    let (status, answer) =
        f.h.call(
            Method::POST,
            &records_of("acc_casc_threads"),
            &f.h.b,
            Some(row.principal),
            Some(body),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{answer}");
    let thread = resource_id(&answer);
    let thread_path = records_of(&format!("acc_casc_threads/{thread}"));
    let (status, read) = f.h.get(&thread_path, &f.h.b, f.h.b.admin).await;
    assert_eq!(status, StatusCode::OK, "{read}");
    let (status, answer) = f.h.delete(&f.h.b, f.h.b.admin, "acc_casc_threads", &thread).await;
    assert_eq!(
        (status, code(&answer)),
        (StatusCode::FORBIDDEN, "FORBIDDEN"),
        "the admin deletes no thread itself: {answer}"
    );

    let (status, answer) = f.h.delete(&f.h.b, f.h.b.admin, "acc_casc_boxes", &boxed).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{answer}");
    let (status, read) = f.h.get(&thread_path, &f.h.b, f.h.b.admin).await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "the thread went with its mailbox: {read}"
    );
}

/// Spec p2/25 R11 inside an apply (kn-dev spec p4/12 C4): a package collection may name a field of
/// the same package as its owner field, though the collection's row is written first. The field is
/// judged when its row is created, so one that is no lookup to `users` refuses the apply.
#[sqlx::test(migrations = false)]
async fn a_package_collection_owned_by_its_own_field_applies(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let version = |id: &'static str, collection: &'static str, field: Value| Version {
        id,
        version: "1.0.0",
        files: vec![
            records(
                "collections",
                json!([{ "name": collection, "displayName": "Owned", "ownerField": "member", "ownerScope": "PORTAL" }]),
            ),
            records("fields", json!([field])),
        ],
        permissions: json!({ "system": [], "objects": [{ "collection": collection, "actions": ["read"] }] }),
    };
    let lookup = json!({ "collectionId": "acc_owned_items", "name": "member", "fieldType": "LOOKUP",
        "displayName": "Member", "referenceCollectionId": "users" });
    let stored = f.stored(&version("acc-owned", "acc_owned_items", lookup)).await;
    let applied = f.applied(&install_of(&stored), true).await;
    assert_eq!(applied["data"]["attributes"]["operation"], "install", "{applied}");
    let mut admin = f.h.tdb.admin().await;
    let owner: (Option<String>, Option<String>) = sqlx::query_as(
        "SELECT owner_field, owner_scope FROM collection WHERE tenant_id = $1 AND name = 'acc_owned_items'",
    )
    .bind(f.h.b.uuid())
    .fetch_one(&mut admin)
    .await
    .unwrap();
    assert_eq!(owner, (Some("member".to_owned()), Some("PORTAL".to_owned())));
    drop(admin);

    // An owner field that is not a lookup to users is refused where its row is created, and the
    // apply writes nothing.
    let text = json!({ "collectionId": "acc_plain_items", "name": "member", "fieldType": "STRING",
        "displayName": "Member" });
    let stored = f.stored(&version("acc-plain", "acc_plain_items", text)).await;
    let planned = install_of(&stored);
    let digest = f.digest(&planned).await;
    let (status, answer) = f.apply(&planned, &digest, true).await;
    assert_eq!(
        (status, code(&answer)),
        (StatusCode::BAD_REQUEST, "INVALID_OWNER_FIELD"),
        "{answer}"
    );
    let count =
        f.h.count(
            "SELECT count(*) FROM collection WHERE tenant_id = $1 AND name = 'acc_plain_items'",
            &f.h.b,
        )
        .await;
    assert_eq!(count, 0);
}
