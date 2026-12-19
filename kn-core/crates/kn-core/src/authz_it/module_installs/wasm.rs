//! Kn-dev spec p4/11 on the core process as `serve` wires it: a module's wasm hooks and
//! validators in a record write. The version is fetched from the local HTTPS host and installed
//! through the install routes, so the bindings are the wasm contributor's rows and the code is
//! the store's bytes; record writes go through the record routes. What a client sees is also in
//! kn-dev's `acceptance/modules/tests/wasm-runtime.spec.ts`; these cases check what only the
//! database, the telemetry and a second definition snapshot show.
//!
//! Two guests run here. The **stub** (kn-sdk-rust `crates/kn-extension/stub`, vendored at
//! `crates/core-wasm/wit/vectors/kn-extension-stub.wasm`) acts on the written record's `name`. The **probe**
//! (`crates/core-wasm/tests/guest`) acts on its capability's `key`: `echo` rejects with the
//! `write` it was given, and `change-text` sets the fields of the install's module settings.

use super::*;

const STUB: &[u8] = include_bytes!("../../../../core-wasm/wit/vectors/kn-extension-stub.wasm");
const PROBE: &[u8] = include_bytes!("../../../../core-wasm/tests/probe.wasm");
const WORLD: &str = "kn:extension/write@1.0.0";

/// `call` until it is not `503`: a client retries a busy answer, which is what a request right
/// after a change of the authorization bundle (an install, a new collection) may get.
async fn unbusy<F, Fut>(mut call: F) -> (StatusCode, Value)
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = (StatusCode, Value)>,
{
    let mut answer = (StatusCode::SERVICE_UNAVAILABLE, Value::Null);
    for _ in 0..50 {
        answer = call().await;
        if answer.0 != StatusCode::SERVICE_UNAVAILABLE {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    answer
}

/// A user collection of tenant `b` with STRING fields `name`, `note` and `code`, and history.
async fn scratch(h: &Harness, name: &str) -> String {
    let (status, body) = unbusy(|| {
        h.post(
            &h.b,
            h.b.admin,
            "collections",
            json!({"name": name, "displayName": name, "trackHistory": true}),
        )
    })
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let collection = body["data"]["id"].as_str().unwrap().to_owned();
    for field in ["name", "note", "code"] {
        add_field(h, &collection, json!({"name": field, "fieldType": "STRING"})).await;
    }
    collection
}

async fn add_field(h: &Harness, collection: &str, attributes: Value) -> String {
    let field = json!({"data": {"type": "fields", "attributes": attributes,
        "relationships": {"collectionId": {"data": {"type": "collections", "id": collection}}}}});
    let path = api_path(&h.b, "fields");
    let (status, body) = unbusy(|| h.call(Method::POST, &path, &h.b, Some(h.b.admin), Some(field.clone()))).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    body["data"]["id"].as_str().unwrap().to_owned()
}

/// One hook or validator of a test module.
#[derive(Clone)]
struct Capability {
    validator: bool,
    key: &'static str,
    collections: Vec<String>,
    extra: Value,
}

fn hook(key: &'static str, collection: &str) -> Capability {
    Capability {
        validator: false,
        key,
        collections: vec![collection.to_owned()],
        extra: json!({"events": ["beforeCreate", "beforeUpdate", "beforeDelete"], "writes": ["note"]}),
    }
}

fn validator(key: &'static str, collection: &str) -> Capability {
    Capability {
        validator: true,
        key,
        collections: vec![collection.to_owned()],
        extra: json!({}),
    }
}

impl Capability {
    fn with(mut self, extra: Value) -> Self {
        for (member, value) in extra.as_object().into_iter().flatten() {
            self.extra[member] = value.clone();
        }
        self
    }
}

/// A module whose code is `code`, with `capabilities`, its principal granted everything on
/// `objects`.
struct Module<'a> {
    id: &'a str,
    version: &'a str,
    code: &'a [u8],
    capabilities: Vec<Capability>,
    /// The collections the principal may read, create, edit and delete.
    objects: Vec<String>,
    /// Field restrictions of the principal: `(collection, field, visibility)`.
    fields: Vec<(String, String, &'static str)>,
    /// The component's `limits`.
    limits: Value,
    /// The code is a JavaScript bundle.
    javascript: bool,
    /// A calculator of this key instead of hooks (kn-dev spec p10/06 R3).
    calculator: Option<&'static str>,
}

impl<'a> Module<'a> {
    fn stub(id: &'a str, collection: &str) -> Self {
        Self {
            id,
            version: "1.0.0",
            code: STUB,
            capabilities: vec![hook("guard", collection), validator("check", collection)],
            objects: vec![collection.to_owned()],
            fields: Vec::new(),
            limits: Value::Null,
            javascript: false,
            calculator: None,
        }
    }

    fn probe(id: &'a str, collection: &str, key: &'static str) -> Self {
        Self {
            code: PROBE,
            capabilities: vec![hook(key, collection)],
            ..Self::stub(id, collection)
        }
    }

    fn manifest_extra(&self) -> Value {
        if let Some(key) = self.calculator {
            return json!({
                "wasmComponents": [{
                    "key": "code", "path": "wasm/code.wasm", "sha256": core_modules::sha256_hex(self.code),
                    "world": "kn:extension/calculation@1.0.0"
                }],
                "calculators": [{"key": key, "runtime": "wasm", "wasm": {"component": "code"}}],
            });
        }
        let mut component = json!({
            "key": "code", "path": "wasm/code.wasm", "sha256": core_modules::sha256_hex(self.code), "world": WORLD
        });
        if !self.limits.is_null() {
            component["limits"] = self.limits.clone();
        }
        if self.javascript {
            component["type"] = json!("javascript");
        }
        let entry = |c: &Capability| {
            let mut entry = json!({
                "key": c.key, "collections": c.collections, "runtime": "wasm", "wasm": {"component": "code"}
            });
            for (member, value) in c.extra.as_object().into_iter().flatten() {
                entry[member] = value.clone();
            }
            entry
        };
        let hooks: Vec<Value> = self.capabilities.iter().filter(|c| !c.validator).map(entry).collect();
        let validators: Vec<Value> = self.capabilities.iter().filter(|c| c.validator).map(entry).collect();
        let mut extra = json!({"wasmComponents": [component]});
        if !hooks.is_empty() {
            extra["hooks"] = json!(hooks);
        }
        if !validators.is_empty() {
            extra["validators"] = json!(validators);
        }
        extra
    }

    fn permissions(&self) -> Value {
        let objects: Vec<Value> = self
            .objects
            .iter()
            .map(|c| json!({"collection": c, "actions": ["read", "create", "edit", "delete"]}))
            .collect();
        let fields: Vec<Value> = self
            .fields
            .iter()
            .map(|(c, f, v)| json!({"collection": c, "field": f, "visibility": v}))
            .collect();
        json!({"system": [], "objects": objects, "fields": fields})
    }
}

impl Fixture {
    /// Serves `module`'s version with its code; the manifest's URL.
    fn serve_wasm(&self, module: &Module<'_>) -> String {
        let version = Version {
            id: module.id,
            version: module.version,
            files: Vec::new(),
            permissions: module.permissions(),
        };
        let url = self.serve_with(&version, &module.manifest_extra());
        self.files.lock().unwrap().insert(
            format!("/m/{}/{}/wasm/code.wasm", module.id, module.version),
            Served {
                status: 200,
                content_type: "application/wasm",
                body: module.code.to_vec(),
                delay: Duration::ZERO,
            },
        );
        url
    }

    /// Fetches `module`'s version into tenant `b`'s store; the answer.
    async fn fetch_wasm(&self, module: &Module<'_>) -> (StatusCode, Value) {
        let url = self.serve_wasm(module);
        let body = json!({ "data": { "type": VERSIONS, "attributes": { "url": url } } });
        // Right after another install this replica's authorization bundle may still converge:
        // a `503 DATABASE_BUSY` is retried, as a client would.
        let mut answer = (StatusCode::SERVICE_UNAVAILABLE, Value::Null);
        for _ in 0..50 {
            answer = self
                .h
                .call(
                    Method::POST,
                    &api_path(&self.h.b, VERSIONS),
                    &self.h.b,
                    Some(self.h.b.admin),
                    Some(body.clone()),
                )
                .await;
            if answer.0 != StatusCode::SERVICE_UNAVAILABLE {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        answer
    }

    /// Fetches and installs `module`; the install's id.
    async fn install_wasm(&self, module: &Module<'_>) -> Uuid {
        let (status, body) = self.fetch_wasm(module).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let (install, _) = self.install(&resource_id(&body)).await;
        // The write path reads a moved definition from the database (C21), so a write right
        // after an install already runs its bindings: there is nothing to wait for.
        install
    }

    /// A create, retried while this replica's authorization bundle converges after an install
    /// change (`503`, as a client would): a principal's read scope needs it.
    pub(super) async fn create(&self, collection: &str, attributes: Value) -> (StatusCode, Value) {
        let mut answer = (StatusCode::SERVICE_UNAVAILABLE, Value::Null);
        for _ in 0..50 {
            answer = self
                .h
                .post(&self.h.b, self.h.b.admin, collection, attributes.clone())
                .await;
            if answer.0 != StatusCode::SERVICE_UNAVAILABLE {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        answer
    }

    /// The records of `collection` named `name`.
    async fn named(&self, collection: &str, name: &str) -> Vec<Value> {
        let path = format!("{}?filter[name][eq]={name}", api_path(&self.h.b, collection));
        let (status, body) = self
            .h
            .call(Method::GET, &path, &self.h.b, Some(self.h.b.admin), None)
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body["data"].as_array().cloned().unwrap_or_default()
    }
}

fn first_error(body: &Value) -> &Value {
    &body["errors"][0]
}

/// R1, R4, C2, R6, C4, R7, C5, C8: a hook allows, changes, rejects and conflicts, and a validator
/// answers at its field; nothing of a refused write is stored.
#[sqlx::test(migrations = false)]
async fn a_hook_allows_changes_rejects_and_conflicts(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    scratch(&f.h, "things").await;
    f.install_wasm(&Module::stub("stub-a", "things")).await;

    let (status, body) = f.create("things", json!({"name": "allow"})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");

    let (status, body) = f.create("things", json!({"name": "change"})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["data"]["attributes"]["note"], "set by the stub", "{body}");

    let (status, body) = f.create("things", json!({"name": "reject"})).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    let error = first_error(&body);
    assert_eq!(error["code"], "MODULE_REJECTED");
    assert_eq!(error["detail"], "The stub rejects this record");
    assert_eq!(error["source"]["pointer"], "/data/attributes/name");
    assert_eq!(error["meta"]["moduleCode"], "STUB_REJECTED");
    assert_eq!(error["meta"]["module"], "stub-a");
    assert_eq!(error["meta"]["version"], "1.0.0");
    assert_eq!(error["meta"]["capability"], "guard");
    assert!(
        f.named("things", "reject").await.is_empty(),
        "a rejected write stores nothing"
    );

    let (status, body) = f.create("things", json!({"name": "conflict"})).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(first_error(&body)["code"], "MODULE_CONFLICT");
    assert_eq!(first_error(&body)["meta"]["moduleCode"], "STUB_CONFLICT");

    let (status, body) = f.create("things", json!({"name": "ok", "code": "bad"})).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(first_error(&body)["code"], "MODULE_REJECTED");
    assert_eq!(first_error(&body)["source"]["pointer"], "/data/attributes/code");
    assert_eq!(first_error(&body)["meta"]["capability"], "check");
}

impl Fixture {
    async fn created(&self, collection: &str, attributes: Value) -> String {
        let (status, body) = self.create(collection, attributes).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        resource_id(&body)
    }

    async fn update(&self, collection: &str, id: &str, attributes: Value) -> (StatusCode, Value) {
        self.h
            .patch(&self.h.b, self.h.b.admin, collection, id, attributes)
            .await
    }

    async fn remove(&self, collection: &str, id: &str) -> (StatusCode, Value) {
        self.h.delete(&self.h.b, self.h.b.admin, collection, id).await
    }

    /// Sets the install's resolved module settings: what the probe's `change-text` sets.
    async fn module_settings(&self, install: Uuid, settings: Value) {
        let mut admin = self.h.tdb.admin().await;
        sqlx::query("UPDATE tenant_module SET setting_defaults = $2, settings = '{}' WHERE id = $1")
            .bind(install)
            .bind(settings)
            .execute(&mut admin)
            .await
            .unwrap();
    }

    async fn bindings(&self) -> i64 {
        self.h
            .count(
                "SELECT count(*) FROM module_wasm_binding WHERE tenant_id = $1",
                &self.h.b,
            )
            .await
    }

    async fn versions_of(&self, collection: &str) -> i64 {
        let mut admin = self.h.tdb.admin().await;
        sqlx::query_scalar(
            "SELECT count(*) FROM data_record_version v JOIN collection c ON c.id = v.collection_id \
             WHERE c.tenant_id = $1 AND c.name = $2",
        )
        .bind(self.h.b.uuid())
        .bind(collection)
        .fetch_one(&mut admin)
        .await
        .unwrap()
    }
}

fn failed(body: &Value) -> (&str, &str) {
    let error = first_error(body);
    (
        error["code"].as_str().unwrap_or(""),
        error["meta"]["reason"].as_str().unwrap_or(""),
    )
}

/// R3: a rejection rolls back and emits nothing: no record, no version.
#[sqlx::test(migrations = false)]
async fn a_rejection_rolls_back_and_emits_nothing(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    scratch(&f.h, "things").await;
    f.install_wasm(&Module::stub("stub-a", "things")).await;
    f.created("things", json!({"name": "allow"})).await;
    let versions = f.versions_of("things").await;
    assert_eq!(versions, 1);
    for name in ["reject", "conflict", "trap"] {
        let (status, body) = f.create("things", json!({"name": name})).await;
        assert!(status.is_client_error(), "{name}: {body}");
        assert!(f.named("things", name).await.is_empty());
    }
    assert_eq!(
        f.versions_of("things").await,
        versions,
        "a refused write wrote no version"
    );
}

/// C6, C11, D4, R8, C13: a loop ends on fuel, a bomb on memory, a recursion on the stack and a
/// panic as a trap, each `422 MODULE_FAILED` with a static detail and none of the guest's text;
/// a problem at a field the collection lacks is an invalid verdict. No breaker opens: after
/// every failure the next write still runs the hook.
#[sqlx::test(migrations = false)]
async fn failures_answer_a_static_422_and_open_no_breaker(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    scratch(&f.h, "things").await;
    f.install_wasm(&Module::stub("stub-a", "things")).await;
    for (name, reason) in [
        ("loop", "fuel"),
        ("bomb", "memory"),
        ("deep", "stack"),
        ("trap", "trap"),
        ("bad-verdict", "invalid-verdict"),
    ] {
        let (status, body) = f.create("things", json!({"name": name})).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{name}: {body}");
        assert_eq!(failed(&body), ("MODULE_FAILED", reason), "{name}: {body}");
        assert_eq!(
            first_error(&body)["detail"],
            "Module 'stub-a' could not check this write",
            "{name}"
        );
        let text = body.to_string();
        assert!(
            !text.contains("stub panic") && !text.contains("no_such_field"),
            "{text}"
        );
        assert!(first_error(&body).get("source").is_none(), "{name}: {body}");
        // The next write passes, and the hook still decides.
        f.created("things", json!({"name": "allow"})).await;
        let (status, _) = f.create("things", json!({"name": "reject"})).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    }
    for _ in 0..8 {
        let (status, _) = f.create("things", json!({"name": "trap"})).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    }
    let (status, body) = f.create("things", json!({"name": "change"})).await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "after many failures the next call still runs: {body}"
    );
    assert_eq!(body["data"]["attributes"]["note"], "set by the stub");
}

/// R5, C5: a before-delete hook keeps a record; its refusal has no `source`.
#[sqlx::test(migrations = false)]
async fn a_before_delete_hook_keeps_a_record(pool: PgPoolOptions, connect: PgConnectOptions) {
    // This test exercises the hook's verdict. Allow time for delete preparation and the guest
    // to run on a loaded runner. The deadline itself is covered by the write-budget test below.
    let settings = [("wasm.write.deadline-ms", "5000"), ("wasm.write.budget-ms", "10000")];
    let f = Fixture::new(pool, connect, &settings).await;
    scratch(&f.h, "things").await;
    f.install_wasm(&Module::stub("stub-a", "things")).await;
    let kept = f.created("things", json!({"name": "keep"})).await;
    let other = f.created("things", json!({"name": "allow"})).await;
    let (status, body) = f.remove("things", &kept).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(first_error(&body)["code"], "MODULE_REJECTED");
    assert_eq!(first_error(&body)["meta"]["moduleCode"], "STUB_KEPT");
    assert!(first_error(&body).get("source").is_none(), "{body}");
    assert_eq!(f.named("things", "keep").await.len(), 1);
    let (status, body) = f.remove("things", &other).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
}

/// R9, R16: with `failurePolicy: ignore` a hook that cannot decide lets the write through and
/// its change is dropped; a rejection and a conflict are never ignored; a validator always fails
/// closed.
#[sqlx::test(migrations = false)]
async fn ignore_lets_a_failure_through_and_never_a_rejection(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    scratch(&f.h, "things").await;
    let mut module = Module::stub("stub-a", "things");
    module.capabilities = vec![hook("guard", "things").with(json!({"failurePolicy": "ignore"}))];
    f.install_wasm(&module).await;
    for name in ["trap", "loop", "bad-verdict"] {
        let (status, body) = f.create("things", json!({"name": name})).await;
        assert_eq!(status, StatusCode::CREATED, "{name}: {body}");
        assert!(body["data"]["attributes"]["note"].is_null(), "{body}");
    }
    let (status, body) = f.create("things", json!({"name": "reject"})).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    let (status, _) = f.create("things", json!({"name": "conflict"})).await;
    assert_eq!(status, StatusCode::CONFLICT);

    // A validator has no policy: the probe's `trap` validator fails the write.
    scratch(&f.h, "others").await;
    let mut probe = Module::probe("probe-v", "others", "allow");
    probe.capabilities = vec![validator("trap", "others")];
    f.install_wasm(&probe).await;
    let (status, body) = f.create("others", json!({"name": "x"})).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(failed(&body), ("MODULE_FAILED", "trap"));
}

/// R2, R3, C9: the collection's hooks run in ascending `order`, then the `*` hooks; each sees the
/// record as the earlier ones left it; two hooks of one module on one collection both run.
#[sqlx::test(migrations = false)]
async fn hooks_run_in_order_and_chain(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    scratch(&f.h, "things").await;
    // The stub sets `note` first (order 100); the probe's `echo` (order 200) rejects with the
    // write it saw.
    let mut stub = Module::stub("stub-a", "things");
    stub.capabilities = vec![hook("guard", "things").with(json!({"order": 100}))];
    f.install_wasm(&stub).await;
    let mut echo = Module::probe("probe-e", "things", "echo");
    echo.capabilities = vec![hook("echo", "things").with(json!({"order": 200, "events": ["beforeCreate"]}))];
    let echo_install = f.install_wasm(&echo).await;
    let (status, body) = f.create("things", json!({"name": "change"})).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    let seen = first_error(&body)["detail"].as_str().unwrap().to_owned();
    assert!(
        seen.contains("set by the stub"),
        "the later hook sees the earlier one's change: {seen}"
    );
    assert!(seen.contains("\\\"note\\\"") || seen.contains("note"), "{seen}");

    // The other way round, the echo runs first and sees no note; a `*` hook runs after the
    // collection's own, whatever its order.
    let (status, body) = f.patch_enabled(echo_install, false, false).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let mut star = Module::probe("probe-s", "things", "echo");
    star.capabilities = vec![Capability {
        validator: false,
        key: "echo",
        collections: vec!["*".to_owned()],
        extra: json!({"order": 1, "events": ["beforeCreate"]}),
    }];
    f.install_wasm(&star).await;
    let (status, body) = f.create("things", json!({"name": "change"})).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    let seen = first_error(&body)["detail"].as_str().unwrap();
    assert!(
        seen.contains("set by the stub"),
        "a `*` hook of order 1 runs after the collection's: {seen}"
    );
    assert_eq!(first_error(&body)["meta"]["module"], "probe-s");
}

/// C9: two hooks of one module on one collection both run.
#[sqlx::test(migrations = false)]
async fn two_hooks_of_one_module_on_one_collection_both_run(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    scratch(&f.h, "things").await;
    let mut module = Module::probe("probe-two", "things", "change");
    module.capabilities = vec![
        hook("change", "things").with(json!({"order": 1})),
        hook("reject", "things").with(json!({"order": 2})),
    ];
    f.install_wasm(&module).await;
    let (status, body) = f.create("things", json!({"name": "x"})).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(first_error(&body)["meta"]["capability"], "reject");
    assert_eq!(first_error(&body)["meta"]["moduleCode"], "PROBE_REJECTED");
}

/// R4, C2: a `change` sets only declared `writes`; a field the platform keeps to itself, or one
/// outside `writes`, is `invalid-change` at that field; a changed value the field's rules refuse
/// is `invalid-change`, unless the caller's own fields fail too.
#[sqlx::test(migrations = false)]
async fn a_change_sets_only_what_the_hook_may(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let collection = scratch(&f.h, "things").await;
    add_field(
        &f.h,
        &collection,
        json!({"name": "short", "fieldType": "STRING", "constraints": {"maxLength": 3}}),
    )
    .await;
    let mut module = Module::probe("probe-c", "things", "change-text");
    module.capabilities =
        vec![hook("change-text", "things").with(json!({"writes": ["note", "short"], "events": ["beforeCreate"]}))];
    let install = f.install_wasm(&module).await;

    f.module_settings(install, json!({"note": "from settings"})).await;
    let (status, body) = f.create("things", json!({"name": "x"})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["data"]["attributes"]["note"], "from settings");

    for (settings, field) in [
        (json!({"code": "undeclared"}), "code"),
        (json!({"id": "0198c2c0-0000-7000-8000-000000000001"}), "id"),
        (json!({"createdAt": "2020-01-01T00:00:00Z"}), "createdAt"),
        (json!({"nope": 1}), "nope"),
    ] {
        f.module_settings(install, settings.clone()).await;
        let (status, body) = f.create("things", json!({"name": "x"})).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{settings}: {body}");
        assert_eq!(failed(&body), ("MODULE_FAILED", "invalid-change"), "{settings}: {body}");
        let pointer = first_error(&body)["source"]["pointer"].as_str().unwrap();
        assert_eq!(pointer, format!("/data/attributes/{field}"), "{settings}");
    }

    // A changed value that fails validation is the hook's.
    f.module_settings(install, json!({"short": "too long"})).await;
    let (status, body) = f.create("things", json!({"name": "x"})).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(failed(&body), ("MODULE_FAILED", "invalid-change"));
    assert_eq!(first_error(&body)["source"]["pointer"], "/data/attributes/short");
    assert_eq!(first_error(&body)["meta"]["capability"], "change-text");
}

/// R11, C7: the input is what the principal reads: a field hidden from the principal is in
/// neither `after` nor `changed`; the caller, the change source, the instant and the settings
/// are the write's.
#[sqlx::test(migrations = false)]
async fn the_input_is_what_the_principal_reads(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    scratch(&f.h, "things").await;
    let mut module = Module::probe("probe-e", "things", "echo");
    module.capabilities = vec![hook("echo", "things").with(json!({"writes": []}))];
    module.fields = vec![("things".into(), "code".into(), "HIDDEN")];
    let install = f.install_wasm(&module).await;
    f.module_settings(install, json!({"region": "eu"})).await;
    let (status, body) = f
        .create("things", json!({"name": "visible", "code": "secret-code"}))
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    let seen = first_error(&body)["detail"].as_str().unwrap();
    assert!(seen.contains("visible"), "{seen}");
    assert!(
        !seen.contains("secret-code"),
        "a hidden field reached the guest: {seen}"
    );
    // The create's stamp of `orgNode` (kn-dev spec p9/03 R24) is a change the principal reads.
    assert!(
        seen.contains("[\"name\", \"orgNode\"]"),
        "changed is projected too: {seen}"
    );
    assert!(seen.contains("|things|create|None|None|"), "{seen}");
    assert!(seen.contains("|user|"), "{seen}");
    assert!(seen.contains(&f.h.b.admin.to_string()), "{seen}");
    assert!(seen.contains("|\"API\"|en|"), "{seen}");
    assert!(seen.contains("\"region\":\"eu\""), "{seen}");
}

/// D3, Host functions: a read sees the write's transaction and only the principal's tenant; an
/// undeclared read is `not-declared`.
#[sqlx::test(migrations = false)]
async fn reads_go_through_the_principal(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    scratch(&f.h, "things").await;
    scratch(&f.h, "others").await;
    let mut module = Module::stub("stub-a", "things");
    module.capabilities = vec![hook("guard", "things").with(json!({"reads": ["things"]}))];
    module.objects.push("others".to_owned());
    f.install_wasm(&module).await;
    f.created("things", json!({"name": "allow"})).await;
    f.created("things", json!({"name": "allow"})).await;
    let (status, body) = f.create("things", json!({"name": "read", "code": "things"})).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(first_error(&body)["detail"], "found 2", "{body}");
    // Readable by the principal, but not declared by the capability.
    let (_, body) = f.create("things", json!({"name": "read", "code": "others"})).await;
    assert_eq!(first_error(&body)["detail"], "not-declared", "{body}");
    let (_, body) = f.create("things", json!({"name": "read", "code": "users"})).await;
    assert_eq!(first_error(&body)["detail"], "not-declared", "{body}");
}

/// C14, C18, D6: the guest's clock is the write's stamp.
#[sqlx::test(migrations = false)]
async fn the_clock_is_the_stamp(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    scratch(&f.h, "things").await;
    f.install_wasm(&Module::stub("stub-a", "things")).await;
    let (status, body) = f.create("things", json!({"name": "clock"})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let attributes = &body["data"]["attributes"];
    let read: jiff::Timestamp = attributes["note"].as_str().unwrap().parse().unwrap();
    let created: jiff::Timestamp = attributes["createdAt"].as_str().unwrap().parse().unwrap();
    let updated: jiff::Timestamp = attributes["updatedAt"].as_str().unwrap().parse().unwrap();
    assert_eq!(read, created, "{attributes}");
    assert_eq!(created, updated);
    // An update's clock is its own request's instant, and `updatedAt` is that instant.
    let id = resource_id(&body);
    let (status, body) = f.update("things", &id, json!({"name": "clock", "code": "again"})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let attributes = &body["data"]["attributes"];
    let read: jiff::Timestamp = attributes["note"].as_str().unwrap().parse().unwrap();
    let updated: jiff::Timestamp = attributes["updatedAt"].as_str().unwrap().parse().unwrap();
    assert_eq!(read, updated, "{attributes}");
    assert!(updated > created);
}

/// C19: history records the fields a hook set with the install's principal; the version's actor
/// stays the caller.
#[sqlx::test(migrations = false)]
async fn history_records_the_hooks_fields_with_the_principal(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    scratch(&f.h, "things").await;
    let install = f.install_wasm(&Module::stub("stub-a", "things")).await;
    let principal = f.row(install).await.unwrap().principal;
    let id = f.created("things", json!({"name": "change"})).await;
    let plain = f.created("things", json!({"name": "allow"})).await;
    let path = api_path(&f.h.b, &format!("things/{id}/_history"));
    let (status, body) = f.h.get(&path, &f.h.b, f.h.b.admin).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let version = &body["data"][0];
    assert_eq!(
        version["attributes"]["moduleChanges"],
        json!([{"principal": principal, "fields": ["note"]}]),
        "{version}"
    );
    assert_eq!(
        version["relationships"]["changedBy"]["data"]["id"],
        json!(f.h.b.admin),
        "{version}"
    );
    let path = api_path(&f.h.b, &format!("things/{plain}/_history"));
    let (_, body) = f.h.get(&path, &f.h.b, f.h.b.admin).await;
    assert!(body["data"][0]["attributes"].get("moduleChanges").is_none(), "{body}");
}

/// C8: a validator with `fields` runs only when one of them changes.
#[sqlx::test(migrations = false)]
async fn validators_run_only_on_declared_fields(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    scratch(&f.h, "things").await;
    let mut module = Module::probe("probe-v", "things", "allow");
    module.capabilities =
        vec![validator("bad-code", "things").with(json!({"fields": ["note"], "operations": ["update"]}))];
    f.install_wasm(&module).await;
    // Not on create: its `operations` is update only.
    let id = f.created("things", json!({"name": "x", "note": "n"})).await;
    // Not when `note` does not change.
    let (status, body) = f.update("things", &id, json!({"name": "y"})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = f.update("things", &id, json!({"note": "changed"})).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(first_error(&body)["meta"]["moduleCode"], "PROBE_BAD_CODE");
    assert_eq!(first_error(&body)["source"]["pointer"], "/data/attributes/code");
}

/// Limits: past `wasm.write.max-calls` a write fails `call-limit`.
#[sqlx::test(migrations = false)]
async fn past_max_calls_is_call_limit(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[("wasm.write.max-calls", "1")]).await;
    scratch(&f.h, "things").await;
    // A hook and a validator: two calls for one create.
    f.install_wasm(&Module::stub("stub-a", "things")).await;
    let (status, body) = f.create("things", json!({"name": "allow"})).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(failed(&body), ("MODULE_FAILED", "call-limit"));
    assert_eq!(first_error(&body)["meta"]["capability"], "check");
}

/// p10/02 R11: two writes that fit separately exhaust one shared budget in an atomic request.
#[sqlx::test(migrations = false)]
async fn module_call_budget_is_per_request(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[("wasm.write.max-calls", "1")]).await;
    scratch(&f.h, "things").await;
    let mut module = Module::stub("stub-atomic", "things");
    module.capabilities.truncate(1);
    f.install_wasm(&module).await;
    f.created("things", json!({"name": "outside"})).await;

    let path = api_path(&f.h.b, "operations");
    let assertion = f.h.running.assertion(f.h.b.uuid(), Some(f.h.b.admin), "POST", &path);
    let response =
        f.h.http
            .post(f.h.running.url(&path))
            .header(kn_service::assertion::HEADER, assertion)
            .header(
                "content-type",
                "application/vnd.api+json; ext=\"https://jsonapi.org/ext/atomic\"",
            )
            .body(
                json!({"atomic:operations": [
                    {"op": "add", "data": {"type": "things", "attributes": {"name": "first"}}},
                    {"op": "add", "data": {"type": "things", "attributes": {"name": "second"}}}
                ]})
                .to_string(),
            )
            .send()
            .await
            .unwrap();
    let (status, body) = read(response).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(failed(&body), ("MODULE_FAILED", "call-limit"));
    assert_eq!(first_error(&body)["source"]["pointer"], "/atomic:operations/1");
    let (status, rows) = f.h.get(&api_path(&f.h.b, "things"), &f.h.b, f.h.b.admin).await;
    assert_eq!(status, StatusCode::OK, "{rows}");
    let rows = rows["data"].as_array().unwrap();
    assert_eq!(rows.len(), 1, "no writes from the group should commit");
    assert_eq!(rows[0]["attributes"]["name"], "outside");
}

/// R10, C12, D7: a disabled module's hook does not run, an enabled one runs again, and an
/// uninstall removes the bindings; each change moves the bound collection's definition version.
#[sqlx::test(migrations = false)]
async fn a_disabled_or_uninstalled_modules_hook_does_not_run(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    scratch(&f.h, "things").await;
    let install = f.install_wasm(&Module::stub("stub-a", "things")).await;
    assert_eq!(f.bindings().await, 2);
    let (status, _) = f.create("things", json!({"name": "reject"})).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);

    let (status, body) = f.patch_enabled(install, false, false).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(f.bindings().await, 0);
    let (status, body) = f.create("things", json!({"name": "reject"})).await;
    assert_eq!(status, StatusCode::CREATED, "a disabled module's hook ran: {body}");
    let (status, body) = f.create("things", json!({"name": "change"})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert!(body["data"]["attributes"]["note"].is_null(), "{body}");

    let (status, body) = f.patch_enabled(install, true, false).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(f.bindings().await, 2);
    let (status, _) = f.create("things", json!({"name": "reject"})).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);

    f.applied(&uninstall_of(install, false), true).await;
    assert_eq!(f.bindings().await, 0);
    let (status, body) = f.create("things", json!({"name": "reject"})).await;
    assert_eq!(status, StatusCode::CREATED, "an uninstalled module's hook ran: {body}");
}

/// C12, D7, rule 3: a pod whose registry is stale never runs a removed binding. The rows are
/// removed and the version bumped behind the process's back (no `ConfigChanged`): the write reads
/// the version in its transaction before the first call and starts again from the database.
#[sqlx::test(migrations = false)]
async fn a_stale_pod_never_runs_a_removed_binding(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    scratch(&f.h, "things").await;
    f.install_wasm(&Module::stub("stub-a", "things")).await;
    let (status, _) = f.create("things", json!({"name": "conflict"})).await;
    assert_eq!(status, StatusCode::CONFLICT, "the registry holds the binding");
    let mut admin = f.h.tdb.admin().await;
    sqlx::query("DELETE FROM module_wasm_binding WHERE tenant_id = $1")
        .bind(f.h.b.uuid())
        .execute(&mut admin)
        .await
        .unwrap();
    sqlx::query("UPDATE collection SET current_version = current_version + 1 WHERE tenant_id = $1 AND name = 'things'")
        .bind(f.h.b.uuid())
        .execute(&mut admin)
        .await
        .unwrap();
    for name in ["conflict", "reject", "change"] {
        let (status, body) = f.create("things", json!({"name": name})).await;
        assert_eq!(
            status,
            StatusCode::CREATED,
            "a removed binding ran on a stale pod ({name}): {body}"
        );
        assert!(body["data"]["attributes"]["note"].is_null(), "{body}");
    }
}

/// C3, D1: `*` binds every user collection, later ones too; a system collection never binds.
#[sqlx::test(migrations = false)]
async fn star_binds_every_user_collection_and_new_ones(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    scratch(&f.h, "things").await;
    // The probe's `reject` needs nothing of the record: the principal reads only `things`, so on
    // a later collection the hook is given the record's id and nothing else (R11).
    let mut module = Module::probe("probe-s", "things", "reject");
    module.capabilities = vec![Capability {
        validator: false,
        key: "reject",
        collections: vec!["*".to_owned()],
        extra: json!({"events": ["beforeCreate"]}),
    }];
    f.install_wasm(&module).await;
    let (status, body) = f.create("things", json!({"name": "x"})).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    scratch(&f.h, "later").await;
    let (status, body) = f.create("later", json!({"name": "x"})).await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "a later collection is bound too: {body}"
    );
    // A setup write is no user collection: the module cannot block it.
    scratch(&f.h, "reject").await;

    let mut system = Module::stub("stub-sys", "users");
    system.objects = vec!["things".to_owned()];
    let (status, body) = f.fetch_wasm(&system).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, body) = f.plan(&install_of(&resource_id(&body))).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let blockers = body["data"]["attributes"]["blockers"].as_array().unwrap();
    assert!(
        blockers.iter().any(|b| b["code"] == "WASM_DECLARATION_INVALID"),
        "{blockers:?}"
    );
}

/// R12: the declarations are checked against the principal's consented grants, and the capability
/// limit at the plan; consent lists each capability with its reads and writes.
#[sqlx::test(migrations = false)]
async fn declarations_and_the_capability_limit_are_checked_at_the_plan(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[("wasm.write.max-capabilities-per-collection", "1")]).await;
    scratch(&f.h, "things").await;
    scratch(&f.h, "others").await;
    let codes = |body: &Value| -> Vec<String> {
        body["data"]["attributes"]["blockers"]
            .as_array()
            .unwrap()
            .iter()
            .map(|b| b["code"].as_str().unwrap().to_owned())
            .collect()
    };
    // Two capabilities on one collection, with a limit of one.
    let (_, fetched) = f.fetch_wasm(&Module::stub("stub-a", "things")).await;
    let (_, body) = f.plan(&install_of(&resource_id(&fetched))).await;
    assert!(codes(&body).contains(&"WASM_CAPABILITY_LIMIT".to_owned()), "{body}");

    // `reads` a collection the principal's grants do not read; `writes` an audit field.
    let mut module = Module::stub("stub-b", "things");
    module.capabilities = vec![hook("guard", "things").with(json!({"reads": ["others"], "writes": ["createdAt"]}))];
    let (_, fetched) = f.fetch_wasm(&module).await;
    let (_, body) = f.plan(&install_of(&resource_id(&fetched))).await;
    let blockers = body["data"]["attributes"]["blockers"].as_array().unwrap();
    let pointers: Vec<&str> = blockers
        .iter()
        .filter(|b| b["code"] == "WASM_DECLARATION_INVALID")
        .filter_map(|b| b["pointer"].as_str())
        .collect();
    assert!(pointers.contains(&"/hooks/0/reads/0"), "{blockers:?}");
    assert!(pointers.contains(&"/hooks/0/writes/0"), "{blockers:?}");

    // A plan within the consent lists the capability.
    let mut module = Module::stub("stub-c", "others");
    module.capabilities = vec![hook("guard", "others").with(json!({"reads": ["others"]}))];
    let (_, fetched) = f.fetch_wasm(&module).await;
    let (_, body) = f.plan(&install_of(&resource_id(&fetched))).await;
    assert_eq!(codes(&body), Vec::<String>::new(), "{body}");
    let capability = &body["data"]["attributes"]["consent"]["capabilities"][0];
    assert_eq!(capability["kind"], "hook");
    assert_eq!(capability["reads"], json!(["others"]));
    assert_eq!(capability["writes"], json!(["note"]));
    assert_eq!(capability["disclosesReads"], true);
}

/// C15, Where calls run: deleting the collection (DDL) runs no hook, though a record's own
/// delete is refused.
#[sqlx::test(migrations = false)]
async fn platform_deletes_run_no_hook(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    let collection = scratch(&f.h, "things").await;
    let install = f.install_wasm(&Module::stub("stub-a", "things")).await;
    let kept = f.created("things", json!({"name": "keep"})).await;
    let (status, _) = f.remove("things", &kept).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    // The module is uninstalled first: its grants name the collection. Its own hook cannot
    // refuse its cleanup.
    f.applied(&uninstall_of(install, false), true).await;
    let path = format!(
        "{}/{collection}?confirmDestructive=true",
        api_path(&f.h.b, "collections")
    );
    let (status, body) = f.h.call(Method::DELETE, &path, &f.h.b, Some(f.h.b.admin), None).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
}

const BUNDLE: &[u8] = include_bytes!("../../../../core-wasm/wit/vectors/stub.js");

/// C10, C17, JavaScript: a bundle runs on the vendored engine as a hook and a validator; it has no
/// `fetch`; a bundle that does not compile is a plan blocker.
#[sqlx::test(migrations = false)]
async fn a_javascript_bundle_runs_on_the_engine(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    scratch(&f.h, "things").await;
    let mut module = Module::stub("stub-js", "things");
    module.code = BUNDLE;
    module.javascript = true;
    f.install_wasm(&module).await;
    let (status, body) = f.create("things", json!({"name": "change"})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["data"]["attributes"]["note"], "set by the stub");
    let (status, body) = f.create("things", json!({"name": "net"})).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(
        first_error(&body)["detail"],
        "ReferenceError",
        "there is no fetch: {body}"
    );
    let (status, body) = f.create("things", json!({"name": "ok", "code": "bad"})).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(first_error(&body)["meta"]["moduleCode"], "STUB_BAD_CODE");
    let (status, body) = f.create("things", json!({"name": "trap"})).await;
    assert_eq!(failed(&body), ("MODULE_FAILED", "trap"), "{status} {body}");
    assert!(!body.to_string().contains("stub panic"), "{body}");

    let mut broken = Module::stub("stub-js-bad", "things");
    broken.code = b"export function beforeSave( {";
    broken.javascript = true;
    let (status, fetched) = f.fetch_wasm(&broken).await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "the fetch checks a bundle's text only: {fetched}"
    );
    let (_, body) = f.plan(&install_of(&resource_id(&fetched))).await;
    let blockers = body["data"]["attributes"]["blockers"].as_array().unwrap();
    assert!(
        blockers
            .iter()
            .any(|b| b["code"] == "WASM_COMPONENT_INVALID" && b["pointer"] == "/wasmComponents/0"),
        "{blockers:?}"
    );
}

/// Host functions: an install whose principal is not `ACTIVE` runs nothing: the write fails
/// `503 MODULE_UNAVAILABLE` `unavailable`, and passes again once the principal is active.
#[sqlx::test(migrations = false)]
async fn a_suspended_principal_reads_nothing(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    scratch(&f.h, "things").await;
    let install = f.install_wasm(&Module::stub("stub-a", "things")).await;
    f.created("things", json!({"name": "allow"})).await;
    let principal = f.row(install).await.unwrap().principal;
    let set_status = |status: &'static str| {
        let tdb = &f.h.tdb;
        async move {
            let mut admin = tdb.admin().await;
            sqlx::query("UPDATE platform_user SET status = $2 WHERE id = $1")
                .bind(principal)
                .bind(status)
                .execute(&mut admin)
                .await
                .unwrap();
        }
    };
    set_status("INACTIVE").await;
    let (status, body) = f.h.post(&f.h.b, f.h.b.admin, "things", json!({"name": "allow"})).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert_eq!(failed(&body), ("MODULE_UNAVAILABLE", "unavailable"), "{body}");
    assert_eq!(first_error(&body)["detail"], "Module 'stub-a' is unavailable");
    set_status("ACTIVE").await;
    f.created("things", json!({"name": "allow"})).await;
}

/// C6: a `write` over `wasm.write.max-input-bytes` does not start; a verdict over
/// `wasm.write.max-output-bytes` fails. Both repeat with the same input: `422`.
#[sqlx::test(migrations = false)]
async fn input_and_output_past_their_caps_fail(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[("wasm.write.max-output-bytes", "1024")]).await;
    scratch(&f.h, "things").await;
    let mut module = Module::probe("probe-c", "things", "change-text");
    module.capabilities = vec![hook("change-text", "things").with(json!({"events": ["beforeCreate"]}))];
    let install = f.install_wasm(&module).await;
    f.module_settings(install, json!({"note": "small"})).await;
    f.created("things", json!({"name": "x"})).await;
    // The default input cap is 256 KiB.
    let (status, body) = f
        .create("things", json!({"name": "x", "code": "c".repeat(300_000)}))
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(failed(&body), ("MODULE_FAILED", "input-too-large"));
    // The change is the install's settings: 2 KiB of them pass the 1 KiB output cap.
    f.module_settings(install, json!({"note": "n".repeat(2048)})).await;
    let (status, body) = f.create("things", json!({"name": "x"})).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(failed(&body), ("MODULE_FAILED", "output-too-large"));
}

/// Limits, D4: the write's budget bounds every call. With all the fuel a call may have and a
/// budget of 10 ms, a looping guest ends on the clock: `503 MODULE_UNAVAILABLE` `deadline`.
#[sqlx::test(migrations = false)]
async fn the_write_budget_spans_every_call(pool: PgPoolOptions, connect: PgConnectOptions) {
    let settings = [
        ("wasm.write.fuel", "10000000000"),
        ("wasm.fuel-per-second-per-tenant", "100000000000"),
        ("wasm.write.budget-ms", "10"),
    ];
    let f = Fixture::new(pool, connect, &settings).await;
    scratch(&f.h, "things").await;
    f.install_wasm(&Module::stub("stub-a", "things")).await;
    let (status, body) = f.h.post(&f.h.b, f.h.b.admin, "things", json!({"name": "loop"})).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert_eq!(failed(&body), ("MODULE_UNAVAILABLE", "deadline"), "{body}");
}

/// D3: the call's read limits. With `wasm.write.max-reads` at 0 a declared read is
/// `limit-exceeded`, which the stub reports.
#[sqlx::test(migrations = false)]
async fn read_limits_are_enforced(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[("wasm.write.max-reads", "0")]).await;
    scratch(&f.h, "things").await;
    let mut module = Module::stub("stub-a", "things");
    module.capabilities = vec![hook("guard", "things").with(json!({"reads": ["things"]}))];
    f.install_wasm(&module).await;
    let (status, body) = f.create("things", json!({"name": "read", "code": "things"})).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(first_error(&body)["detail"], "limit-exceeded", "{body}");
}

/// C15: a delete's `MASTER_DETAIL` cascade runs the child's before-delete hooks: a guard on a
/// child cannot be bypassed by deleting its parent.
#[sqlx::test(migrations = false)]
async fn a_cascade_runs_child_delete_hooks(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    scratch(&f.h, "parents").await;
    let children = scratch(&f.h, "children").await;
    add_field(
        &f.h,
        &children,
        json!({"name": "parent", "fieldType": "MASTER_DETAIL", "referenceTarget": "parents"}),
    )
    .await;
    f.install_wasm(&Module::stub("stub-a", "children")).await;
    let parent = f.created("parents", json!({"name": "p"})).await;
    let body = json!({"data": {"type": "children", "attributes": {"name": "keep"},
        "relationships": {"parent": {"data": {"type": "parents", "id": parent}}}}});
    let (status, created) =
        f.h.call(
            Method::POST,
            &api_path(&f.h.b, "children"),
            &f.h.b,
            Some(f.h.b.admin),
            Some(body),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let path = format!("{}/{parent}?confirmDestructive=true", api_path(&f.h.b, "parents"));
    let (status, body) = f.h.call(Method::DELETE, &path, &f.h.b, Some(f.h.b.admin), None).await;
    let left = f.named("children", "keep").await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "the child's hook keeps it: {body}; left {left:?}; created {created}"
    );
    assert_eq!(first_error(&body)["meta"]["moduleCode"], "STUB_KEPT");
    assert_eq!(
        f.named("parents", "p").await.len(),
        1,
        "the parent's delete rolled back"
    );
    assert_eq!(f.named("children", "keep").await.len(), 1);
}

/// Kn-dev spec p9/03 R33: a capability's record read runs in the write's own transaction, so it
/// sees the write's node binding: a caller bound to region X finds none of the root's records,
/// the same caller at the root finds both.
#[sqlx::test(migrations = false)]
async fn records_get_is_scoped(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect, &[]).await;
    scratch(&f.h, "things").await;
    let mut module = Module::stub("stub-a", "things");
    module.capabilities = vec![hook("guard", "things").with(json!({"reads": ["things"]}))];
    f.install_wasm(&module).await;
    f.created("things", json!({"name": "allow"})).await;
    f.created("things", json!({"name": "allow"})).await;

    let b = &f.h.b;
    let x = f.h.region_node(b, "X").await;
    let mut admin = f.h.tdb.admin().await;
    let profile: Uuid = sqlx::query_scalar(
        "SELECT profile_id FROM org_assignment WHERE tenant_id = $1 AND user_id = $2 AND org_node_id = $1",
    )
    .bind(b.uuid())
    .bind(b.admin)
    .fetch_one(&mut admin)
    .await
    .unwrap();
    drop(admin);
    let (status, body) = f.h.assign(b, b.admin, b.admin, x, profile).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let assignment = resource_id(&body);

    let path = api_path(b, "things");
    let body = create_body("things", json!({"name": "read", "code": "things"}));
    let now = jiff::Timestamp::now().as_second();
    let claims = json!({
        "iss": kn_service::assertion::ISSUER, "aud": crate::AUDIENCE, "iat": now, "exp": now + 30,
        "tid": b.uuid().to_string(), "sub": b.admin.to_string(), "amr": "oidc",
        "htm": "POST", "htu": path, "nid": x.to_string(), "aid": assignment,
    });
    let answer =
        f.h.http
            .post(f.h.running.url(&path))
            .header(kn_service::assertion::HEADER, f.h.running.sign_bound(&claims))
            .header("content-type", "application/vnd.api+json")
            .body(body.to_string())
            .send()
            .await
            .unwrap();
    let (status, body) = read(answer).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(first_error(&body)["detail"], "found 0", "{body}");

    let (_, body) = f.create("things", json!({"name": "read", "code": "things"})).await;
    assert_eq!(first_error(&body)["detail"], "found 2", "{body}");
}

const CALCULATOR_PROBE: &[u8] = include_bytes!("../../../../core-wasm/tests/calculator-probe.wasm");

/// Kn-dev spec p10/06 R2, R3, R14: a kind owned by an installed module names the module's
/// wasm calculator; the run's subjects are computed in the sandbox from the stored version's
/// component, and the run records the component's digest and the module's version.
#[sqlx::test(migrations = false)]
async fn a_wasm_calculator_of_an_installed_module_computes_a_run(pool: PgPoolOptions, connect: PgConnectOptions) {
    use crate::authz_it::calculations::{RUNS, create_run, define, run_row, settled};
    let f = Fixture::new(pool, connect, &[]).await;
    let h = &f.h;
    define(h, "people", json!([{"name": "title", "type": "STRING"}])).await;
    define(
        h,
        "statements",
        json!([
            {"name": "title", "type": "STRING"},
            {"name": "total", "type": "STRING"},
            {"name": "count", "type": "INTEGER"},
            {"name": "run", "type": "LOOKUP", "reference": {"collection": RUNS}},
            {"name": "person", "type": "LOOKUP", "reference": {"collection": "people"}},
        ]),
    )
    .await;
    for i in 0..2 {
        let (status, body) = f.create("people", json!({"title": format!("p{i}")})).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    let component = Box::leak(
        wit_component::ComponentEncoder::default()
            .module(CALCULATOR_PROBE)
            .unwrap()
            .validate(true)
            .encode()
            .unwrap()
            .into_boxed_slice(),
    );
    let module = Module {
        code: component,
        calculator: Some("statement"),
        capabilities: Vec::new(),
        // The calculator reads its input subjects as the module's consented principal.
        ..Module::stub("calc-mod", "people")
    };
    f.install_wasm(&module).await;
    let mut admin = h.tdb.admin().await;
    sqlx::query(
        "INSERT INTO calculation_kind (id, tenant_id, key, display_name, description, owner, engine, \
         subject_collection, as_of_required, outputs) VALUES ($1, $2, 'doubling', 'Doubling', 'x', 'module:calc-mod', \
         '{\"type\":\"wasm\",\"capability\":\"statement\"}'::jsonb, 'people', false, $3)",
    )
    .bind(Uuid::now_v7())
    .bind(h.b.uuid())
    .bind(json!([{"key": "statement", "collection": "statements", "runField": "run", "subjectField": "person"}]))
    .execute(&mut admin)
    .await
    .unwrap();
    let (status, body) = unbusy(|| create_run(h, "2026-01", json!({}))).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let id = resource_id(&body);
    let row = settled(h, &id, "CALCULATED").await;
    assert_eq!(row["subjectsSucceeded"], json!(2), "{row}");
    let rows = run_row(h, &id).await;
    let engine = &rows["engine"];
    assert_eq!(engine["type"], json!("wasm"), "{rows}");
    assert_eq!(engine["digest"], json!(core_modules::sha256_hex(component)), "{rows}");
    assert_eq!(engine["moduleVersion"], json!("1.0.0"), "{rows}");
    let (status, list) = h.get(&api_path(&h.b, "statements"), &h.b, h.b.admin).await;
    assert_eq!(status, StatusCode::OK, "{list}");
    let found = list["data"].as_array().unwrap();
    assert_eq!(found.len(), 2, "{list}");
    assert_eq!(found[0]["attributes"]["total"], json!("0.00"), "{list}");
}
