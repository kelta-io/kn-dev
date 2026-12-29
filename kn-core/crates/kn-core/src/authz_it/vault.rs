//! Spec p3/05 stage B: tenant `credentials` on the generic record routes and config apply,
//! through the real Core router, a real PostgreSQL and NATS (spec §6's `core_vault::it` rows:
//! core-vault is pure, so they run here, beside the routes they call).

use std::fmt::Write as _;

use super::apply_prereqs::pat;
use super::config_plan::{SETUP, item_path, step_of};
use super::*;
use futures::TryStreamExt as _;
use tracing::span;

const CREDENTIALS: &str = "credentials";
const CONSENT: &str = "config.apply.destructive-by-pat";
const NEEDS_SESSION: &str = "DESTRUCTIVE_NEEDS_SESSION";

fn properties(repository: &str) -> Value {
    json!({"apiBaseUrl": "https://api.github.com", "repository": repository})
}

/// A create body; `secret` as given (absent when `None`).
fn credential(name: &str, secret: Option<Value>) -> Value {
    let mut attributes = json!({
        "name": name,
        "credentialType": "github-token",
        "description": "deploys the site",
        "properties": properties("acme/site"),
    });
    if let Some(secret) = secret {
        attributes["secret"] = secret;
    }
    json!({"data": {"type": CREDENTIALS, "attributes": attributes}})
}

fn update(id: &str, attributes: Value) -> Value {
    json!({"data": {"type": CREDENTIALS, "id": id, "attributes": attributes}})
}

fn token(value: &str) -> Value {
    json!({"token": value})
}

fn collection_path(tenant: &T) -> String {
    api_path(tenant, CREDENTIALS)
}

fn item(tenant: &T, id: &str) -> String {
    api_path(tenant, &format!("{CREDENTIALS}/{id}"))
}

/// The answer with its `Cache-Control`.
async fn send(
    h: &Harness,
    method: Method,
    path: &str,
    tenant: &T,
    user: Uuid,
    body: Option<Value>,
) -> (StatusCode, Option<String>, Value) {
    let response = h.send(method, path, tenant, Some(user), body).await;
    let cache = response
        .headers()
        .get("cache-control")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let (status, body) = read(response).await;
    (status, cache, body)
}

/// Creates `name` with `secret` as the tenant's admin: its id.
async fn created(h: &Harness, tenant: &T, name: &str, secret: Option<Value>) -> String {
    let (status, body) = h
        .call(
            Method::POST,
            &collection_path(tenant),
            tenant,
            Some(tenant.admin),
            Some(credential(name, secret)),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    resource_id(&body)
}

async fn patched(h: &Harness, tenant: &T, id: &str, attributes: Value) -> Value {
    let (status, body) = h
        .call(
            Method::PATCH,
            &item(tenant, id),
            tenant,
            Some(tenant.admin),
            Some(update(id, attributes)),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body
}

async fn fetched(h: &Harness, tenant: &T, id: &str) -> Value {
    let (status, body) = h.get(&item(tenant, id), tenant, tenant.admin).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body
}

/// Sets the tenant's PAT consent on a session.
async fn consent(h: &Harness, tenant: &T) {
    let route = format!("/{}/api/admin/setting-values", tenant.slug);
    let body =
        json!({"data": {"type": "setting-values", "attributes": {"scope": "tenant", "key": CONSENT, "value": true}}});
    let (status, body) = h
        .call(Method::POST, &route, tenant, Some(tenant.admin), Some(body))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}

/// The vault audit entries of `credential`, oldest first, once `expected` arrived (the running
/// service's relay publishes them and its audit writer stores them).
async fn audited(h: &Harness, tenant: &T, credential: &str, expected: usize) -> Vec<(String, Value)> {
    let mut admin = h.tdb.admin().await;
    let mut rows: Vec<(String, Value)> = Vec::new();
    for _ in 0..150 {
        rows = sqlx::query_as(
            "SELECT event_type, details FROM audit_event WHERE tenant_id = $1 AND target_id = $2 \
             AND event_type LIKE 'vault-credential.%' ORDER BY occurred_at, id",
        )
        .bind(tenant.uuid())
        .bind(credential)
        .fetch_all(&mut admin)
        .await
        .unwrap();
        if rows.len() >= expected {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    rows
}

fn types(rows: &[(String, Value)]) -> Vec<&str> {
    rows.iter().map(|(t, _)| t.as_str()).collect()
}

/// Every log line and span field of the process, on this thread (`sqlx::test` runs on a
/// current-thread runtime, so the service's tasks run here).
#[derive(Clone, Default)]
pub(super) struct Lines(pub(super) Arc<Mutex<Vec<String>>>);

struct Fields(String);

impl Visit for Fields {
    fn record_str(&mut self, field: &Field, value: &str) {
        let _ = write!(self.0, " {}={value}", field.name());
    }
    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        let _ = write!(self.0, " {}={value:?}", field.name());
    }
}

impl<S: tracing::Subscriber> Layer<S> for Lines {
    fn on_event(&self, event: &tracing::Event<'_>, _: Context<'_, S>) {
        let mut fields = Fields(event.metadata().target().to_owned());
        event.record(&mut fields);
        self.0.lock().unwrap().push(fields.0);
    }

    fn on_new_span(&self, attrs: &span::Attributes<'_>, _: &span::Id, _: Context<'_, S>) {
        let mut fields = Fields(attrs.metadata().name().to_owned());
        attrs.record(&mut fields);
        self.0.lock().unwrap().push(fields.0);
    }

    fn on_record(&self, _: &span::Id, values: &span::Record<'_>, _: Context<'_, S>) {
        let mut fields = Fields(String::new());
        values.record(&mut fields);
        self.0.lock().unwrap().push(fields.0);
    }
}

fn hex(text: &str) -> String {
    text.bytes().fold(String::new(), |mut out, b| {
        let _ = write!(out, "{b:02x}");
        out
    })
}

/// Every table of every schema whose rows hold `canary`, as text or as the bytes of a `bytea`.
pub(super) async fn tables_holding(h: &Harness, canary: &str) -> Vec<String> {
    tables_holding_any(h, &[canary]).await
}

/// [`tables_holding`] for any of `canaries`, in one pass over the tables.
pub(super) async fn tables_holding_any(h: &Harness, canaries: &[&str]) -> Vec<String> {
    assert!(!canaries.is_empty(), "nothing to look for");
    let patterns: Vec<String> = canaries
        .iter()
        .flat_map(|canary| [format!("%{canary}%"), format!("%{}%", hex(canary))])
        .collect();
    let mut admin = h.tdb.admin().await;
    let tables: Vec<(String, String)> = sqlx::query_as(
        "SELECT table_schema::text, table_name::text FROM information_schema.tables \
         WHERE table_type = 'BASE TABLE' AND table_schema NOT IN ('pg_catalog', 'information_schema')",
    )
    .fetch_all(&mut admin)
    .await
    .unwrap();
    let mut holding = Vec::new();
    for (schema, table) in tables {
        let mut query = sqlx::QueryBuilder::<sqlx::Postgres>::new(format!(
            "SELECT count(*) FROM \"{schema}\".\"{table}\" t WHERE row_to_json(t)::text LIKE ANY("
        ));
        query.push_bind(&patterns).push(")");
        let count: i64 = query.build_query_scalar().fetch_one(&mut admin).await.unwrap();
        if count > 0 {
            holding.push(format!("{schema}.{table}"));
        }
    }
    holding
}

/// Every JetStream message (every stream) whose subject, headers or payload holds `canary`.
pub(super) async fn messages_holding(h: &Harness, canary: &str) -> Vec<String> {
    messages_holding_any(h, &[canary]).await
}

/// [`messages_holding`] for any of `canaries`, in one pass over the streams.
pub(super) async fn messages_holding_any(h: &Harness, canaries: &[&str]) -> Vec<String> {
    assert!(!canaries.is_empty(), "nothing to look for");
    let jetstream = h.nats.jetstream();
    let names: Vec<String> = jetstream.stream_names().try_collect().await.unwrap();
    let mut holding = Vec::new();
    for name in names {
        let mut stream = jetstream.get_stream(&name).await.unwrap();
        let state = stream.info().await.unwrap().state.clone();
        for sequence in state.first_sequence..=state.last_sequence {
            let Ok(message) = stream.get_raw_message(sequence).await else {
                continue;
            };
            let text = format!(
                "{} {:?} {}",
                message.subject,
                message.headers,
                String::from_utf8_lossy(&message.payload)
            );
            if canaries.iter().any(|canary| text.contains(canary)) {
                holding.push(format!("{name}#{sequence}"));
            }
        }
    }
    holding
}

/// C3, C4, C16, R10: a canary secret through create, replace, clear, rebind, test and delete
/// reaches no answer, table (outbox, `KELTA_RECORDS`' rows, versions, audit, test rows), stream,
/// log line or span.
#[sqlx::test(migrations = false)]
async fn the_secret_reaches_no_stage_event_history_audit_or_log(pool: PgPoolOptions, connect: PgConnectOptions) {
    let lines = Lines::default();
    let _guard = tracing::subscriber::set_default(tracing_subscriber::registry().with(lines.clone()));
    let (port, _) = crate::testing::https_server(answer("200 OK", r#"{"permissions": {"push": true}}"#)).await;
    let h = with_stand_in(pool, connect, port, &[]).await;
    let canaries = [
        "vaultCanaryOne7Qx",
        "vaultCanaryTwo8Rz",
        "vaultCanaryThree9Sw",
        "vaultCanaryFour0Tv",
    ];
    let mut answers = Vec::new();
    let (status, _, body) = send(
        &h,
        Method::POST,
        &collection_path(&h.b),
        &h.b,
        h.b.admin,
        Some(credential("deploy", Some(token(canaries[0])))),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let id = resource_id(&body);
    answers.push(body);
    answers.push(
        patched(
            &h,
            &h.b,
            &id,
            json!({"description": "rotated", "secret": token(canaries[1])}),
        )
        .await,
    );
    answers.push(patched(&h, &h.b, &id, json!({"secret": null})).await);
    answers.push(patched(&h, &h.b, &id, json!({"secret": token(canaries[2])})).await);
    answers.push(fetched(&h, &h.b, &id).await);
    answers.push(h.get(&collection_path(&h.b), &h.b, h.b.admin).await.1);
    answers.push(
        h.get(
            &api_path(&h.b, &format!("{CREDENTIALS}/{id}/_history")),
            &h.b,
            h.b.admin,
        )
        .await
        .1,
    );
    // A refused write that names a secret answers without it.
    let (status, refused) = h
        .call(
            Method::PATCH,
            &item(&h.b, &id),
            &h.b,
            Some(h.b.admin),
            Some(update(
                &id,
                json!({"properties": {"repository": "?"}, "secret": token(canaries[0])}),
            )),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
    answers.push(refused);
    let (status, body) = h.delete(&h.b, h.b.admin, CREDENTIALS, &id).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    // The test path: tx1 opens the secret, the call sends it, tx2 records the result.
    let tested_id = at_stand_in(&h, &h.b, "tested", port, canaries[3]).await;
    let test = tested(&h, &h.b, &tested_id).await;
    assert_eq!(attributes(&test)["code"], json!("OK"), "{test}");
    answers.push(test);
    answers.push(h.get(&api_path(&h.b, "credential-tests"), &h.b, h.b.admin).await.1);
    // Every write is audited (and so relayed) before anything is searched.
    let audits = audited(&h, &h.b, &id, 7).await;
    assert_eq!(audits.len(), 7, "{audits:?}");
    let audits = audited(&h, &h.b, &tested_id, 3).await;
    assert_eq!(audits.len(), 3, "{audits:?}");
    assert_eq!(tables_holding_any(&h, &canaries).await, Vec::<String>::new());
    assert_eq!(messages_holding_any(&h, &canaries).await, Vec::<String>::new());
    for canary in canaries {
        for answer in &answers {
            assert!(!answer.to_string().contains(canary), "{answer}");
        }
        let lines = lines.0.lock().unwrap();
        assert!(!lines.is_empty());
        assert!(lines.iter().all(|line| !line.contains(canary)), "{canary}");
    }
}

/// C3, B6: a refused secret answers `400` at `/data/attributes/secret/<member>` (or at the
/// secret) with a static detail: never the value, a member name it does not define, or the
/// schema's limits. (No tenant type's secret has a `pattern`; the static detail of one is
/// `core_vault::types`' unit tests.)
#[sqlx::test(migrations = false)]
async fn secret_errors_carry_no_value_or_schema_detail(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let long = "vaultLongCanary".repeat(20);
    let cases = [
        (
            json!({"token": 731_904_118}),
            "/data/attributes/secret/token",
            "type",
            "731904118",
        ),
        (
            json!({"token": long}),
            "/data/attributes/secret/token",
            "maxLength",
            "vaultLongCanary",
        ),
        (
            json!({"token": ""}),
            "/data/attributes/secret/token",
            "minLength",
            "minLength",
        ),
        (
            json!({"token": "a", "vaultMemberCanary": "b"}),
            "/data/attributes/secret",
            "additionalProperties",
            "vaultMemberCanary",
        ),
        (
            json!("vaultStringCanary"),
            "/data/attributes/secret",
            "type",
            "vaultStringCanary",
        ),
        (json!({}), "/data/attributes/secret/token", "required", "required"),
    ];
    for (secret, pointer, constraint, absent) in cases {
        let (status, body) = h
            .call(
                Method::POST,
                &collection_path(&h.b),
                &h.b,
                Some(h.b.admin),
                Some(credential("deploy", Some(secret.clone()))),
            )
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{secret}: {body}");
        let error = &body["errors"][0];
        assert_eq!(error["source"]["pointer"], json!(pointer), "{secret}: {body}");
        assert_eq!(error["code"], json!(constraint), "{secret}: {body}");
        // The error without its `meta`: the request id is random hex, which may hold "255".
        let mut shown = error.clone();
        shown.as_object_mut().unwrap().remove("meta");
        let text = shown.to_string();
        assert!(!text.contains(absent) || absent == constraint, "{secret}: {body}");
        for limit in ["255", "writeOnly"] {
            assert!(!text.contains(limit), "{secret}: {body}");
        }
    }
    let (status, body) = h.get(&collection_path(&h.b), &h.b, h.b.admin).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"], json!([]), "a refused secret writes nothing");
}

/// C4: only the vault's store names `credential_secret` in SQL, and every generic read (list,
/// get, include, history, the config items, the export) carries the computed attributes only.
#[sqlx::test(migrations = false)]
async fn no_generic_read_selects_credential_secret(pool: PgPoolOptions, connect: PgConnectOptions) {
    // The source: no `FROM`/`JOIN` of a secret table outside the store.
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut offending = Vec::new();
    let mut pending = vec![root];
    while let Some(dir) = pending.pop() {
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                if !path.ends_with("target") {
                    pending.push(path);
                }
                continue;
            }
            if path.extension().is_none_or(|e| e != "rs")
                || path.ends_with("vault/store.rs")
                || path.ends_with("authz_it/vault.rs")
            {
                continue;
            }
            let text = std::fs::read_to_string(&path).unwrap().to_lowercase();
            for table in ["credential_secret", "platform_credential_secret"] {
                if [
                    format!("from {table}"),
                    format!("join {table}"),
                    format!("into {table}"),
                ]
                .iter()
                .any(|sql| text.contains(sql.as_str()))
                {
                    offending.push(path.display().to_string());
                }
            }
        }
    }
    assert_eq!(offending, Vec::<String>::new());

    // The routes: a canary set through the route is in none of their answers.
    let h = Harness::new(pool, connect).await;
    let canary = "vaultReadCanary4Tq";
    let id = created(&h, &h.b, "deploy", Some(token(canary))).await;
    let mut admin = h.tdb.admin().await;
    sqlx::query(
        "INSERT INTO credential_test (id, tenant_id, credential_id, status, code, duration_ms, tested_at, updated_at) \
         VALUES ($1, $2, $3, 'PASSED', 'OK', 12, now(), now())",
    )
    .bind(Uuid::now_v7())
    .bind(h.b.uuid())
    .bind(crate::testing::parse_any(&id).unwrap())
    .execute(&mut admin)
    .await
    .unwrap();
    let reads = [
        collection_path(&h.b),
        item(&h.b, &id),
        api_path(&h.b, &format!("{CREDENTIALS}/{id}/_history")),
        api_path(&h.b, "credential-tests?include=credential"),
        config_path(&h.b, "types/credentials/items"),
    ];
    for path in &reads {
        let (status, body) = h.get(path, &h.b, h.b.admin).await;
        assert_eq!(status, StatusCode::OK, "{path}: {body}");
        let text = body.to_string();
        assert!(!text.contains(canary), "{path}: {body}");
        assert!(!text.contains("envelope"), "{path}: {body}");
    }
    let (_, included) = h
        .get(&api_path(&h.b, "credential-tests?include=credential"), &h.b, h.b.admin)
        .await;
    assert_eq!(
        included["included"][0]["attributes"]["secretSet"],
        json!(true),
        "{included}"
    );
    let tree = h.tree(&h.b).await;
    assert!(!tree.0.iter().any(|f| f.to_string().contains(canary)));
    let file = tree
        .0
        .iter()
        .find(|f| f["path"] == item_path(CREDENTIALS, "deploy"))
        .unwrap();
    assert!(!file["content"].as_str().unwrap().contains("secret"), "{file}");
}

/// C2, C4, C5: the answers carry the computed attributes on list, get, write and include;
/// `meta.secretCleared` and `Cache-Control: no-store` follow a secret write; neither `secret` nor
/// a computed attribute is a query field or an input.
#[sqlx::test(migrations = false)]
async fn credentials_answer_the_computed_attributes(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let admin = h.b.admin;
    let (status, cache, body) = send(
        &h,
        Method::POST,
        &collection_path(&h.b),
        &h.b,
        admin,
        Some(credential("deploy", Some(token("first")))),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(cache.as_deref(), Some("no-store"));
    let id = resource_id(&body);
    let created = attributes(&body).clone();
    assert_eq!(created["secretSet"], json!(true), "{body}");
    assert_eq!(created["secretUpdatedBy"], json!(admin.to_string()), "{body}");
    for name in crate::vault::COMPUTED_ATTRIBUTES {
        assert!(created.get(name).is_some(), "{name}: {body}");
    }
    assert!(body.get("meta").is_none(), "{body}");

    // A description alone: no secret written, no `no-store`, the secret's instant unchanged.
    let (status, cache, body) = send(
        &h,
        Method::PATCH,
        &item(&h.b, &id),
        &h.b,
        admin,
        Some(update(&id, json!({"description": "again"}))),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_ne!(cache.as_deref(), Some("no-store"));
    assert_eq!(attributes(&body)["secretUpdatedAt"], created["secretUpdatedAt"]);

    // A rebind without a secret clears it and says so.
    let (status, cache, body) = send(
        &h,
        Method::PATCH,
        &item(&h.b, &id),
        &h.b,
        admin,
        Some(update(&id, json!({"properties": properties("acme/other")}))),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(cache.as_deref(), Some("no-store"));
    assert_eq!(body["meta"]["secretCleared"], json!(true), "{body}");
    assert_eq!(attributes(&body)["secretSet"], json!(false), "{body}");
    assert_eq!(attributes(&body)["secretUpdatedAt"], Value::Null, "{body}");

    // A normalized-equal binding is no rebind.
    patched(&h, &h.b, &id, json!({"secret": token("second")})).await;
    let body = patched(
        &h,
        &h.b,
        &id,
        json!({"properties": {"apiBaseUrl": "https://API.github.com:443/", "repository": "acme/other"}}),
    )
    .await;
    assert!(body.get("meta").is_none(), "{body}");
    assert_eq!(attributes(&body)["secretSet"], json!(true), "{body}");

    // List and get carry them; a sparse fieldset names fields only.
    let (_, list) = h.get(&collection_path(&h.b), &h.b, admin).await;
    assert_eq!(list["data"][0]["attributes"]["secretSet"], json!(true), "{list}");
    let (status, sparse) = h
        .get(
            &api_path(&h.b, &format!("{CREDENTIALS}/{id}?fields[credentials]=name")),
            &h.b,
            admin,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{sparse}");
    assert_eq!(attributes(&sparse), &json!({"name": "deploy"}), "{sparse}");

    // Not query fields.
    for query in [
        "fields[credentials]=secretSet",
        "fields[credentials]=secret",
        "filter[secretSet][eq]=true",
        "filter[secret][eq]=x",
        "sort=lastTestedAt",
        "sort=secret",
    ] {
        let (status, body) = h
            .get(&api_path(&h.b, &format!("{CREDENTIALS}?{query}")), &h.b, admin)
            .await;
        assert_eq!(
            (status, code(&body)),
            (StatusCode::BAD_REQUEST, "INVALID_QUERY"),
            "{query}: {body}"
        );
    }

    // Not inputs: refused like an unknown attribute.
    let (status, body) = h
        .call(
            Method::PATCH,
            &item(&h.b, &id),
            &h.b,
            Some(admin),
            Some(update(&id, json!({"secretSet": false}))),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["errors"][0]["code"], json!("unknownAttribute"), "{body}");

    // C8: the type is fixed at create, and must allow a tenant.
    let (status, body) = h
        .call(
            Method::PATCH,
            &item(&h.b, &id),
            &h.b,
            Some(admin),
            Some(update(&id, json!({"credentialType": "smtp-login"}))),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        body["errors"][0]["source"]["pointer"],
        json!("/data/attributes/credentialType")
    );
    let mut admin_db = h.tdb.admin().await;
    sqlx::query("UPDATE credential_type SET scopes = '[\"platform\"]' WHERE tenant_id = $1")
        .bind(h.b.uuid())
        .execute(&mut admin_db)
        .await
        .unwrap();
    let (status, body) = h
        .call(
            Method::POST,
            &collection_path(&h.b),
            &h.b,
            Some(admin),
            Some(credential("relay", None)),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["errors"][0]["code"], json!("credentialTypeNotAllowed"), "{body}");
    assert_eq!(
        body["errors"][0]["source"]["pointer"],
        json!("/data/attributes/credentialType")
    );

    // C2: properties against the type's schema.
    sqlx::query("UPDATE credential_type SET scopes = '[\"tenant\"]' WHERE tenant_id = $1")
        .bind(h.b.uuid())
        .execute(&mut admin_db)
        .await
        .unwrap();
    let (status, body) = h
        .call(
            Method::PATCH,
            &item(&h.b, &id),
            &h.b,
            Some(admin),
            Some(update(
                &id,
                json!({"properties": {"apiBaseUrl": "http://plain.example.com", "repository": "a/b"}}),
            )),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        body["errors"][0]["source"]["pointer"],
        json!("/data/attributes/properties/apiBaseUrl"),
        "{body}"
    );
}

/// C3, C4: an apply that changes a description keeps the secret and its instant.
#[sqlx::test(migrations = false)]
async fn apply_that_changes_a_description_keeps_the_secret(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let id = created(&h, &h.b, "deploy", Some(token("kept"))).await;
    let before = fetched(&h, &h.b, &id).await;
    let mut tree = h.tree(&h.b).await.authored();
    tree.edit(&item_path(CREDENTIALS, "deploy"), |item| {
        item["description"] = json!("described by an apply");
    });
    let (status, plan) = h.plan(&h.b, h.b.admin, &tree, json!({})).await;
    assert_eq!(status, StatusCode::OK, "{plan}");
    assert_eq!(plan["data"]["attributes"]["destructive"], json!(false), "{plan}");
    let (status, applied) = h.apply(&h.b, h.b.admin, &tree, &plan, json!({})).await;
    assert_eq!(status, StatusCode::CREATED, "{applied}");
    let after = fetched(&h, &h.b, &id).await;
    assert_eq!(attributes(&after)["description"], json!("described by an apply"));
    assert_eq!(attributes(&after)["secretSet"], json!(true), "{after}");
    assert_eq!(
        attributes(&after)["secretUpdatedAt"],
        attributes(&before)["secretUpdatedAt"]
    );
}

/// C3 (P10): the published item schema of `credentials` names no secret, the package checks
/// pass, and the served type schema and items carry none.
#[sqlx::test(migrations = false)]
async fn the_item_schema_has_no_secret(pool: PgPoolOptions, connect: PgConnectOptions) {
    let published: Value = serde_json::from_str(include_str!(
        "../../../../schemas/config/types/credentials.v1.schema.json"
    ))
    .unwrap();
    let names: Vec<&String> = published["properties"].as_object().unwrap().keys().collect();
    assert!(!names.iter().any(|n| n.to_lowercase().contains("secret")), "{names:?}");
    let registry = crate::wiring::registry().unwrap();
    assert_eq!(
        core_metadata::checks::config_type_problems(&registry),
        Vec::<String>::new()
    );
    let generated = core_metadata::schema::config_type_schema(
        registry.get(CREDENTIALS).unwrap(),
        core_metadata::config::CORE_PACKAGE,
    );
    assert!(generated["properties"].get("secret").is_none(), "{generated}");

    let h = Harness::new(pool, connect).await;
    created(&h, &h.b, "deploy", Some(token("hidden"))).await;
    let (status, served) = h.get(&config_path(&h.b, "types/credentials"), &h.b, h.b.admin).await;
    assert_eq!(status, StatusCode::OK, "{served}");
    assert!(!served.to_string().contains("\"secret\""), "{served}");
    let (status, items) = h
        .get(&config_path(&h.b, "types/credentials/items"), &h.b, h.b.admin)
        .await;
    assert_eq!(status, StatusCode::OK, "{items}");
    assert!(!items.to_string().contains("secret"), "{items}");
}

/// C7: a plan step that changes a binding property is destructive, with and without a secret
/// set; a description or a normalized-equal binding is not; the apply clears the secret.
#[sqlx::test(migrations = false)]
async fn a_plan_that_changes_a_binding_property_is_destructive(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let with = created(&h, &h.b, "with-secret", Some(token("bound"))).await;
    created(&h, &h.b, "without-secret", None).await;
    let base = h.tree(&h.b).await.authored();
    for name in ["with-secret", "without-secret"] {
        let mut tree = base.clone();
        tree.edit(&item_path(CREDENTIALS, name), |item| {
            item["properties"]["repository"] = json!("acme/moved");
        });
        let (status, plan) = h.plan(&h.b, h.b.admin, &tree, json!({})).await;
        assert_eq!(status, StatusCode::OK, "{plan}");
        let steps = plan["data"]["attributes"]["steps"].as_array().unwrap();
        assert_eq!(steps.len(), 1, "{plan}");
        assert_eq!(steps[0]["action"], json!("update"), "{plan}");
        assert_eq!(steps[0]["destructive"], json!(true), "{name}: {plan}");
        assert_eq!(plan["data"]["attributes"]["destructive"], json!(true), "{plan}");
    }
    for edit in [
        json!({"description": "only words"}),
        json!({"properties": {"apiBaseUrl": "https://api.github.com/", "repository": "acme/site"}}),
    ] {
        let mut tree = base.clone();
        tree.edit(&item_path(CREDENTIALS, "with-secret"), |item| {
            for (key, value) in edit.as_object().unwrap() {
                item[key] = value.clone();
            }
        });
        let (status, plan) = h.plan(&h.b, h.b.admin, &tree, json!({})).await;
        assert_eq!(status, StatusCode::OK, "{plan}");
        assert_eq!(
            plan["data"]["attributes"]["destructive"],
            json!(false),
            "{edit}: {plan}"
        );
    }
    let mut tree = base.clone();
    tree.edit(&item_path(CREDENTIALS, "with-secret"), |item| {
        item["properties"]["repository"] = json!("acme/moved");
    });
    let (_, plan) = h.plan(&h.b, h.b.admin, &tree, json!({})).await;
    let (status, applied) = h
        .apply(&h.b, h.b.admin, &tree, &plan, json!({"allowDestructive": true}))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{applied}");
    let after = fetched(&h, &h.b, &with).await;
    assert_eq!(attributes(&after)["secretSet"], json!(false), "{after}");
    let audits = audited(&h, &h.b, &with, 4).await;
    assert_eq!(
        types(&audits),
        [
            "vault-credential.created",
            "vault-credential.secret-set",
            "vault-credential.updated",
            "vault-credential.secret-cleared",
        ],
        "{audits:?}"
    );
    assert_eq!(audits[3].1, json!({"reason": "binding-changed"}));
}

/// C8: a plan that changes a credential's type replaces it.
#[sqlx::test(migrations = false)]
async fn a_plan_that_changes_the_type_is_a_replace(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    created(&h, &h.b, "deploy", Some(token("typed"))).await;
    let mut tree = h.tree(&h.b).await.authored();
    tree.edit(&item_path(CREDENTIALS, "deploy"), |item| {
        item["credentialType"] = json!("smtp-login");
    });
    let (status, plan) = h.plan(&h.b, h.b.admin, &tree, json!({})).await;
    assert_eq!(status, StatusCode::OK, "{plan}");
    assert!(step_of(&plan, CREDENTIALS, "replace").is_some(), "{plan}");
    assert_eq!(plan["data"]["attributes"]["destructive"], json!(true), "{plan}");
}

/// C9: an apply whose caller reads credentials but lacks `MANAGE_CREDENTIALS` refuses a
/// credentials step: the plan reports it `unwritable` with reason `permission` and the apply is
/// `422 ITEM_NOT_WRITABLE` before any write (kn-dev spec p5/15 C8).
#[sqlx::test(migrations = false)]
async fn apply_without_manage_credentials_refuses_a_credentials_step(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    created(&h, &h.b, "deploy", None).await;
    let mut permissions = SETUP.to_vec();
    permissions.push("VIEW_CREDENTIALS");
    let deployer = h.on_profile(&h.b, "Deployers", &permissions).await;
    let mut tree = h.tree(&h.b).await.authored();
    tree.edit(&item_path(CREDENTIALS, "deploy"), |item| {
        item["description"] = json!("by a deployer");
    });
    let (status, plan) = h.plan(&h.b, deployer, &tree, json!({})).await;
    assert_eq!(status, StatusCode::OK, "{plan}");
    let expected = json!([{"type": CREDENTIALS, "key": "deploy", "reason": "permission"}]);
    assert_eq!(plan["data"]["attributes"]["unwritable"], expected, "{plan}");
    let (status, refused) = h.apply(&h.b, deployer, &tree, &plan, json!({})).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{refused}");
    assert_eq!(refused["errors"][0]["code"], "ITEM_NOT_WRITABLE", "{refused}");
    assert_eq!(refused["errors"][0]["meta"]["items"], expected, "{refused}");
    let (status, applied) = h.apply(&h.b, h.b.admin, &tree, &plan, json!({})).await;
    assert_eq!(status, StatusCode::CREATED, "{applied}");
}

/// C9: `VIEW_CREDENTIALS` lists and reads credentials with their computed attributes, and
/// writes none: a test (`POST credential-tests`, a write of the credential's state) is `403`.
#[sqlx::test(migrations = false)]
async fn view_credentials_reads_and_cannot_test(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let id = created(&h, &h.b, "deploy", Some(token("viewed"))).await;
    let viewer = h.user(&h.b, "viewer@tenant-b.example.com", "Standard User").await;
    let (status, list) = h.get(&collection_path(&h.b), &h.b, viewer).await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(list["data"][0]["attributes"]["secretSet"], json!(true), "{list}");
    let (status, one) = h.get(&item(&h.b, &id), &h.b, viewer).await;
    assert_eq!(status, StatusCode::OK, "{one}");
    let forbidden = (StatusCode::FORBIDDEN, "FORBIDDEN");
    let (status, body) = h
        .call(
            Method::POST,
            &collection_path(&h.b),
            &h.b,
            Some(viewer),
            Some(credential("other", None)),
        )
        .await;
    assert_eq!((status, code(&body)), forbidden, "{body}");
    let (status, body) = h
        .call(
            Method::PATCH,
            &item(&h.b, &id),
            &h.b,
            Some(viewer),
            Some(update(&id, json!({"secret": token("theirs")}))),
        )
        .await;
    assert_eq!((status, code(&body)), forbidden, "{body}");
    let (status, body) = h.delete(&h.b, viewer, CREDENTIALS, &id).await;
    assert_eq!((status, code(&body)), forbidden, "{body}");
    let test = json!({"data": {"type": "credential-tests", "relationships": {
        "credential": {"data": {"type": CREDENTIALS, "id": id}}}}});
    let (status, body) = h
        .call(
            Method::POST,
            &api_path(&h.b, "credential-tests"),
            &h.b,
            Some(viewer),
            Some(test),
        )
        .await;
    assert_eq!((status, code(&body)), forbidden, "{body}");
    assert_eq!(attributes(&fetched(&h, &h.b, &id).await)["secretSet"], json!(true));
    assert_eq!(attributes(&fetched(&h, &h.b, &id).await)["lastTestedAt"], Value::Null);
}

/// C10: on a PAT, a write that sets or clears a secret or changes a binding property needs the
/// tenant's consent; a session never does.
#[sqlx::test(migrations = false)]
async fn a_pat_needs_consent_to_set_clear_or_rebind(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let admin = h.b.admin;
    let refused = (StatusCode::FORBIDDEN, NEEDS_SESSION);
    let collection = collection_path(&h.b);
    let (status, body) = pat(
        &h,
        Method::POST,
        &collection,
        &h.b,
        admin,
        Some(credential("deploy", Some(token("by-pat")))),
    )
    .await;
    assert_eq!((status, code(&body)), refused, "{body}");
    let (status, body) = pat(
        &h,
        Method::POST,
        &collection,
        &h.b,
        admin,
        Some(credential("deploy", None)),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let id = resource_id(&body);
    let path = item(&h.b, &id);
    for attributes in [
        json!({"secret": token("by-pat")}),
        json!({"secret": null}),
        json!({"properties": properties("acme/elsewhere")}),
        json!({"description": "and moved", "properties": properties("acme/elsewhere")}),
    ] {
        let (status, body) = pat(
            &h,
            Method::PATCH,
            &path,
            &h.b,
            admin,
            Some(update(&id, attributes.clone())),
        )
        .await;
        assert_eq!((status, code(&body)), refused, "{attributes}: {body}");
    }
    // A session needs no consent.
    patched(&h, &h.b, &id, json!({"secret": token("by-session")})).await;
    consent(&h, &h.b).await;
    let (status, body) = pat(
        &h,
        Method::PATCH,
        &path,
        &h.b,
        admin,
        Some(update(&id, json!({"secret": token("by-pat")}))),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = pat(
        &h,
        Method::PATCH,
        &path,
        &h.b,
        admin,
        Some(update(&id, json!({"properties": properties("acme/elsewhere")}))),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["meta"]["secretCleared"], json!(true), "{body}");
}

/// C10: a PAT may change a description, a display name or `active`, and the secret stays; it
/// may test a credential without the tenant's consent (a test writes no secret).
#[sqlx::test(migrations = false)]
async fn a_pat_may_change_a_description_and_test(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (port, _) = crate::testing::https_server(answer("200 OK", r#"{"permissions": {"push": true}}"#)).await;
    let h = with_stand_in(pool, connect, port, &[]).await;
    let local = at_stand_in(&h, &h.b, "tested", port, "patTested").await;
    let (status, body) = pat(
        &h,
        Method::POST,
        &api_path(&h.b, "credential-tests"),
        &h.b,
        h.b.admin,
        Some(test_body("credential-tests", CREDENTIALS, &local)),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(attributes(&body)["code"], json!("OK"), "{body}");
    let id = created(&h, &h.b, "deploy", Some(token("kept"))).await;
    let path = item(&h.b, &id);
    for change in [
        json!({"description": "by a PAT"}),
        json!({"displayName": "Deploy"}),
        json!({"active": false}),
        json!({"properties": properties("acme/site")}),
    ] {
        let (status, body) = pat(
            &h,
            Method::PATCH,
            &path,
            &h.b,
            h.b.admin,
            Some(update(&id, change.clone())),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{change}: {body}");
        assert_eq!(attributes(&body)["secretSet"], json!(true), "{body}");
    }
}

/// C19: creates, updates, secret sets, clears (explicit and by a binding change), deletes and
/// tests are audited with their details, never with a value.
#[sqlx::test(migrations = false)]
async fn secret_writes_clears_deletes_and_tests_are_audited(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (port, _) = crate::testing::https_server(answer("200 OK", r#"{"permissions": {"push": false}}"#)).await;
    let h = with_stand_in(pool, connect, port, &[]).await;
    let local = at_stand_in(&h, &h.b, "tested", port, "auditedValue0").await;
    tested(&h, &h.b, &local).await;
    let audits = audited(&h, &h.b, &local, 3).await;
    assert_eq!(
        types(&audits),
        [
            "vault-credential.created",
            "vault-credential.secret-set",
            "vault-credential.tested"
        ],
        "{audits:?}"
    );
    assert_eq!(audits[2].1, json!({"status": "FAILED", "code": "INSUFFICIENT_ACCESS"}));
    let id = created(&h, &h.b, "deploy", Some(token("auditedValue1"))).await;
    patched(&h, &h.b, &id, json!({"description": "changed"})).await;
    patched(&h, &h.b, &id, json!({"secret": token("auditedValue2")})).await;
    patched(&h, &h.b, &id, json!({"secret": null})).await;
    patched(&h, &h.b, &id, json!({"secret": token("auditedValue3")})).await;
    patched(&h, &h.b, &id, json!({"properties": properties("acme/moved")})).await;
    let (status, body) = h.delete(&h.b, h.b.admin, CREDENTIALS, &id).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let audits = audited(&h, &h.b, &id, 10).await;
    assert_eq!(
        types(&audits),
        [
            "vault-credential.created",
            "vault-credential.secret-set",
            "vault-credential.updated",
            "vault-credential.secret-set",
            "vault-credential.secret-cleared",
            "vault-credential.secret-set",
            "vault-credential.updated",
            "vault-credential.secret-cleared",
            "vault-credential.deleted",
        ],
        "{audits:?}"
    );
    assert_eq!(
        audits[0].1,
        json!({"credentialType": "github-token", "secretSet": true, "properties": properties("acme/site")})
    );
    assert_eq!(
        audits[2].1,
        json!({"changed": ["description"], "properties": properties("acme/site")})
    );
    assert_eq!(audits[4].1, json!({"reason": "explicit"}));
    assert_eq!(audits[7].1, json!({"reason": "binding-changed"}));
    assert_eq!(audits[8].1, json!({"credentialType": "github-token"}));
    let text = format!("{audits:?}");
    assert!(!text.contains("auditedValue"), "{text}");
}

/// C22, B5: `quota.credentials` is a count quota: past it a create is `409 QUOTA_EXCEEDED`.
#[sqlx::test(migrations = false)]
async fn quota_credentials_is_quota_exceeded(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::with_settings(pool, connect, &[("quota.credentials", "1")]).await;
    created(&h, &h.b, "first", None).await;
    let (status, body) = h
        .call(
            Method::POST,
            &collection_path(&h.b),
            &h.b,
            Some(h.b.admin),
            Some(credential("second", Some(token("over")))),
        )
        .await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::CONFLICT, "QUOTA_EXCEEDED"),
        "{body}"
    );
    assert!(!body.to_string().contains("over\""), "{body}");
}

/// C22: a secret whose RFC 8785 form passes `vault.secret.max-bytes` is refused at the secret.
#[sqlx::test(migrations = false)]
async fn an_oversized_secret_is_refused(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::with_settings(pool, connect, &[("vault.secret.max-bytes", "256")]).await;
    // `{"token":"…"}` is 12 bytes and the value.
    let (status, body) = h
        .call(
            Method::POST,
            &collection_path(&h.b),
            &h.b,
            Some(h.b.admin),
            Some(credential("big", Some(token(&"b".repeat(245))))),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["errors"][0]["code"], json!("maxBytes"), "{body}");
    assert_eq!(
        body["errors"][0]["source"]["pointer"],
        json!("/data/attributes/secret"),
        "{body}"
    );
    assert!(!body.to_string().contains("bbbb"), "{body}");
    created(&h, &h.b, "fits", Some(token(&"b".repeat(244)))).await;
}

// ---- Stage C: tests, platform credentials and the read capability (spec p3/05 C11–C19) ----

const PLATFORM_CREDENTIALS: &str = "platform-credentials";
const SMTP_READ: &str = "/internal/vault/capabilities/notify.smtp/reads";

/// A whole HTTP/1.1 answer for the stand-in destination.
fn answer(status: &str, body: &str) -> String {
    format!(
        "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    )
}

fn local(port: u16) -> Value {
    json!({"apiBaseUrl": format!("https://localhost:{port}"), "repository": "acme/site"})
}

/// A harness whose egress policy lets `localhost:<port>` through (the stand-in's address).
async fn with_stand_in(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
    port: u16,
    settings: &[(&str, &str)],
) -> Harness {
    let hosts = format!("[\"localhost:{port}\"]");
    let mut all = vec![("net.egress.allowed-hosts", hosts.as_str())];
    all.extend_from_slice(settings);
    Harness::with_settings(pool, connect, &all).await
}

/// Creates a `github-token` credential at the stand-in on `port`: its id.
async fn at_stand_in(h: &Harness, tenant: &T, name: &str, port: u16, secret: &str) -> String {
    let body = json!({"data": {"type": CREDENTIALS, "attributes": {
        "name": name, "credentialType": "github-token", "properties": local(port), "secret": token(secret)}}});
    let (status, body) = h
        .call(
            Method::POST,
            &collection_path(tenant),
            tenant,
            Some(tenant.admin),
            Some(body),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    resource_id(&body)
}

fn test_body(kind: &str, credential_kind: &str, id: &str) -> Value {
    json!({"data": {"type": kind, "relationships": {"credential": {"data": {"type": credential_kind, "id": id}}}}})
}

/// `POST /api/credential-tests` of `id` as `user`: status, `Retry-After` and body.
async fn tested_as(h: &Harness, tenant: &T, user: Uuid, id: &str) -> (StatusCode, Option<String>, Value) {
    let response = h
        .send(
            Method::POST,
            &api_path(tenant, "credential-tests"),
            tenant,
            Some(user),
            Some(test_body("credential-tests", CREDENTIALS, id)),
        )
        .await;
    let retry = response
        .headers()
        .get("retry-after")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let (status, body) = read(response).await;
    (status, retry, body)
}

async fn tested(h: &Harness, tenant: &T, id: &str) -> Value {
    let (status, _, body) = tested_as(h, tenant, tenant.admin, id).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    body
}

/// C15, C17: a `github-token` test against a local HTTPS stand-in (the test-only CA, its port in
/// `net.egress.allowed-hosts`) passes on `push: true`, with the token as a bearer, and copies its
/// result to the credential; the list and the row read back on the log routes, which refuse edits.
#[sqlx::test(migrations = false)]
async fn github_token_test_passes_against_a_local_https_server(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (port, heads) =
        crate::testing::https_server(answer("200 OK", r#"{"permissions": {"push": true, "pull": true}}"#)).await;
    let h = with_stand_in(pool, connect, port, &[]).await;
    let id = at_stand_in(&h, &h.b, "deploy", port, "ghTokenPass1").await;
    let body = tested(&h, &h.b, &id).await;
    let row = attributes(&body);
    assert_eq!(row["status"], json!("PASSED"), "{body}");
    assert_eq!(row["code"], json!("OK"), "{body}");
    assert_eq!(row["httpStatus"], json!(200), "{body}");
    assert!(row["durationMs"].as_u64().is_some(), "{body}");
    assert_eq!(
        body["data"]["relationships"]["testedBy"]["data"]["id"],
        json!(h.b.admin.to_string()),
        "{body}"
    );
    assert_eq!(
        body["data"]["relationships"]["credential"]["data"]["id"],
        json!(id),
        "{body}"
    );
    let heads = heads.lock().unwrap().clone();
    assert_eq!(heads.len(), 1, "{heads:?}");
    assert!(heads[0].starts_with("GET /repos/acme/site HTTP/1.1"), "{heads:?}");
    assert!(
        heads[0].to_lowercase().contains("authorization: bearer ghtokenpass1"),
        "{heads:?}"
    );
    let credential = attributes(&fetched(&h, &h.b, &id).await).clone();
    assert_eq!(credential["lastTestStatus"], json!("PASSED"));
    assert_eq!(credential["lastTestCode"], json!("OK"));
    assert_eq!(credential["lastTestedAt"], row["testedAt"]);
    let test_id = resource_id(&body);
    let (status, list) = h.get(&api_path(&h.b, "credential-tests"), &h.b, h.b.admin).await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(list["data"][0]["id"], json!(test_id), "{list}");
    let one = api_path(&h.b, &format!("credential-tests/{test_id}"));
    let (status, got) = h.get(&one, &h.b, h.b.admin).await;
    assert_eq!(status, StatusCode::OK, "{got}");
    let (status, body) = h
        .call(
            Method::PATCH,
            &one,
            &h.b,
            Some(h.b.admin),
            Some(json!({"data": {"type": "credential-tests", "id": test_id, "attributes": {"code": "OK"}}})),
        )
        .await;
    assert!(status.is_client_error(), "{status}: {body}");
    let (status, body) = h.delete(&h.b, h.b.admin, "credential-tests", &test_id).await;
    assert!(status.is_client_error(), "{status}: {body}");
}

/// C17: `push: false` is `FAILED INSUFFICIENT_ACCESS`.
#[sqlx::test(migrations = false)]
async fn push_false_is_insufficient_access(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (port, _) = crate::testing::https_server(answer("200 OK", r#"{"permissions": {"push": false}}"#)).await;
    let h = with_stand_in(pool, connect, port, &[]).await;
    let id = at_stand_in(&h, &h.b, "deploy", port, "ghTokenRead").await;
    let body = tested(&h, &h.b, &id).await;
    assert_eq!(attributes(&body)["status"], json!("FAILED"), "{body}");
    assert_eq!(attributes(&body)["code"], json!("INSUFFICIENT_ACCESS"), "{body}");
    assert_eq!(attributes(&body)["httpStatus"], json!(200), "{body}");
}

/// C17: a `401` is `FAILED REJECTED`; a destination outside the policy is `DESTINATION_BLOCKED`
/// without a call.
#[sqlx::test(migrations = false)]
async fn a_401_is_rejected(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (port, heads) =
        crate::testing::https_server(answer("401 Unauthorized", r#"{"message": "Bad credentials"}"#)).await;
    let h = with_stand_in(pool, connect, port, &[]).await;
    let id = at_stand_in(&h, &h.b, "deploy", port, "ghTokenBad").await;
    let body = tested(&h, &h.b, &id).await;
    assert_eq!(attributes(&body)["code"], json!("REJECTED"), "{body}");
    assert_eq!(attributes(&body)["httpStatus"], json!(401), "{body}");
    let (other, other_heads) = crate::testing::https_server(answer("200 OK", "{}")).await;
    let blocked = at_stand_in(&h, &h.b, "elsewhere", other, "ghTokenBlocked").await;
    let body = tested(&h, &h.b, &blocked).await;
    assert_eq!(attributes(&body)["code"], json!("DESTINATION_BLOCKED"), "{body}");
    assert_eq!(attributes(&body)["httpStatus"], Value::Null, "{body}");
    assert!(other_heads.lock().unwrap().is_empty());
    assert_eq!(heads.lock().unwrap().len(), 1);
}

/// C16: the destination's body (here echoing the token and a canary) is never stored, answered,
/// relayed or logged: only the code is.
#[sqlx::test(migrations = false)]
async fn the_answer_body_is_never_stored(pool: PgPoolOptions, connect: PgConnectOptions) {
    let lines = Lines::default();
    let _guard = tracing::subscriber::set_default(tracing_subscriber::registry().with(lines.clone()));
    let canary = "destinationBodyCanary4Kp";
    let secret = "ghTokenEchoed5Lm";
    let body = format!(r#"{{"permissions": {{"push": true}}, "note": "{canary}", "echo": "{secret}"}}"#);
    let (port, _) = crate::testing::https_server(answer("200 OK", &body)).await;
    let h = with_stand_in(pool, connect, port, &[]).await;
    let id = at_stand_in(&h, &h.b, "deploy", port, secret).await;
    let answer = tested(&h, &h.b, &id).await;
    assert_eq!(attributes(&answer)["code"], json!("OK"), "{answer}");
    let audits = audited(&h, &h.b, &id, 3).await;
    assert_eq!(audits.len(), 3, "{audits:?}");
    assert_eq!(tables_holding_any(&h, &[canary, secret]).await, Vec::<String>::new());
    assert_eq!(messages_holding_any(&h, &[canary, secret]).await, Vec::<String>::new());
    for value in [canary, secret] {
        assert!(!answer.to_string().contains(value), "{answer}");
        let lines = lines.0.lock().unwrap();
        assert!(lines.iter().all(|line| !line.contains(value)), "{value}");
    }
}

/// C16: an envelope that does not open is `SECRET_UNAVAILABLE` and no call is made; no secret
/// is `SECRET_MISSING`.
#[sqlx::test(migrations = false)]
async fn an_unopenable_secret_is_secret_unavailable(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (port, heads) = crate::testing::https_server(answer("200 OK", r#"{"permissions": {"push": true}}"#)).await;
    let h = with_stand_in(pool, connect, port, &[]).await;
    let id = at_stand_in(&h, &h.b, "deploy", port, "ghTokenSpoiled").await;
    h.tdb
        .run_as_platform(&format!(
            "UPDATE credential_secret SET envelope = overlay(envelope placing \
             decode(lpad(to_hex(get_byte(envelope, 40) # 1), 2, '0'), 'hex') from 41 for 1) \
             WHERE credential_id = '{id}'"
        ))
        .await;
    let body = tested(&h, &h.b, &id).await;
    assert_eq!(attributes(&body)["status"], json!("FAILED"), "{body}");
    assert_eq!(attributes(&body)["code"], json!("SECRET_UNAVAILABLE"), "{body}");
    let bare = created(&h, &h.b, "bare", None).await;
    let body = tested(&h, &h.b, &bare).await;
    assert_eq!(attributes(&body)["code"], json!("SECRET_MISSING"), "{body}");
    assert!(heads.lock().unwrap().is_empty());
}

/// C15: a second test of one credential within `vault.test.min-interval-seconds`, or one past
/// the tenant's `vault.test.max-per-minute`, is `429 CREDENTIAL_TEST_TOO_SOON` with
/// `Retry-After`; a refused test spends nothing, and another tenant's budget is its own.
#[sqlx::test(migrations = false)]
async fn the_tenant_test_budget_is_enforced(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (port, heads) = crate::testing::https_server(answer("200 OK", r#"{"permissions": {"push": true}}"#)).await;
    let h = with_stand_in(
        pool,
        connect,
        port,
        &[
            ("vault.test.max-per-minute", "2"),
            ("vault.test.min-interval-seconds", "600"),
        ],
    )
    .await;
    let first = at_stand_in(&h, &h.b, "first", port, "ghBudget1").await;
    let second = at_stand_in(&h, &h.b, "second", port, "ghBudget2").await;
    let third = at_stand_in(&h, &h.b, "third", port, "ghBudget3").await;
    tested(&h, &h.b, &first).await;
    let too_soon = (StatusCode::TOO_MANY_REQUESTS, "CREDENTIAL_TEST_TOO_SOON");
    let (status, retry, body) = tested_as(&h, &h.b, h.b.admin, &first).await;
    assert_eq!((status, code(&body)), too_soon, "{body}");
    let seconds: u64 = retry.unwrap().parse().unwrap();
    assert!((590..=600).contains(&seconds), "{seconds}");
    tested(&h, &h.b, &second).await;
    let (status, retry, body) = tested_as(&h, &h.b, h.b.admin, &third).await;
    assert_eq!((status, code(&body)), too_soon, "{body}");
    let seconds: u64 = retry.unwrap().parse().unwrap();
    assert!((1..=60).contains(&seconds), "{seconds}");
    // Tenant a's budget is untouched.
    let theirs = at_stand_in(&h, &h.a, "theirs", port, "ghBudget4").await;
    tested(&h, &h.a, &theirs).await;
    assert_eq!(heads.lock().unwrap().len(), 3);
    // A type without a test is 422 and spends nothing; the stored rows are the three tests.
    let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM credential_test")
        .fetch_one(&mut h.tdb.admin().await)
        .await
        .unwrap();
    assert_eq!(rows, 3);
}

/// C15, spec p2/24: a test writes the credential's state, so it runs only where a `PATCH` of
/// that credential is admitted, not on the collection's write permission alone. A manager whose
/// profile hides `properties` (which the vault's update validation reads, so the bundle closes
/// their updates of `credentials`) still reads the credential, and its test answers what the
/// `PATCH` answers, `403`, with no test row, no started state and no budget spent: within a budget
/// of one, another manager's test of another credential still runs.
#[sqlx::test(migrations = false)]
async fn a_test_runs_only_where_an_update_is_admitted(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (port, heads) = crate::testing::https_server(answer("200 OK", r#"{"permissions": {"push": true}}"#)).await;
    let h = with_stand_in(pool, connect, port, &[("vault.test.max-per-minute", "1")]).await;
    let refused = at_stand_in(&h, &h.b, "refused", port, "ghRefused1").await;
    let other = at_stand_in(&h, &h.b, "other", port, "ghOther1").await;
    let managers = ["API_ACCESS", "VIEW_CREDENTIALS", "MANAGE_CREDENTIALS"];
    let closed = h.on_profile(&h.b, "Closed managers", &managers).await;
    let open = h.on_profile(&h.b, "Open managers", &managers).await;
    let profile = h.profile(&h.b, "Closed managers").await;
    let collection = h.collection_id(&h.b, CREDENTIALS).await;
    let field: Uuid = sqlx::query_scalar("SELECT id FROM field WHERE collection_id = $1 AND name = 'properties'")
        .bind(collection)
        .fetch_one(&mut h.tdb.admin().await)
        .await
        .unwrap();
    let grant = json!({"profileId": profile, "fieldId": field, "visibility": "HIDDEN"});
    let (status, body) = h.post(&h.b, h.b.admin, "profile-field-permissions", grant).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");

    let (status, body) = h.get(&item(&h.b, &refused), &h.b, closed).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, patched) = h
        .patch(&h.b, closed, CREDENTIALS, &refused, json!({"description": "closed"}))
        .await;
    assert_eq!(
        (status, code(&patched)),
        (StatusCode::FORBIDDEN, "FORBIDDEN"),
        "{patched}"
    );
    let (status, retry, body) = tested_as(&h, &h.b, closed, &refused).await;
    assert_eq!((status, code(&body)), (StatusCode::FORBIDDEN, "FORBIDDEN"), "{body}");
    assert_eq!(detail(&body), detail(&patched), "{body}");
    assert_eq!(retry, None);

    let mut sql = h.tdb.admin().await;
    let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM credential_test")
        .fetch_one(&mut sql)
        .await
        .unwrap();
    assert_eq!(rows, 0);
    let started: i64 =
        sqlx::query_scalar("SELECT count(*) FROM credential_state WHERE last_test_started_at IS NOT NULL")
            .fetch_one(&mut sql)
            .await
            .unwrap();
    assert_eq!(started, 0);
    let spent: i64 = sqlx::query_scalar("SELECT COALESCE(sum(count), 0)::bigint FROM credential_test_budget")
        .fetch_one(&mut sql)
        .await
        .unwrap();
    assert_eq!(spent, 0);
    let stored = attributes(&fetched(&h, &h.b, &refused).await).clone();
    assert_eq!(stored["lastTestedAt"], Value::Null, "{stored}");
    assert_eq!(stored["lastTestStatus"], Value::Null, "{stored}");
    assert!(heads.lock().unwrap().is_empty());

    let (status, _, body) = tested_as(&h, &h.b, open, &other).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(attributes(&body)["code"], json!("OK"), "{body}");
    assert_eq!(heads.lock().unwrap().len(), 1);
}

/// The platform credentials' path under the platform admin's tenant.
fn platform_path(h: &Harness, rest: &str) -> String {
    format!("/{}/api/admin/{rest}", h.a.slug)
}

fn smtp(name: &str, host: &str, password: Option<&str>) -> Value {
    let mut attributes = json!({
        "name": name,
        "credentialType": "smtp-login",
        "properties": {"host": host, "username": "relay-user"},
    });
    if let Some(password) = password {
        attributes["secret"] = json!({"password": password});
    }
    json!({"data": {"type": PLATFORM_CREDENTIALS, "attributes": attributes}})
}

/// Creates a platform `smtp-login` credential as the platform admin: its id.
async fn platform_created(h: &Harness, name: &str, host: &str, password: Option<&str>) -> String {
    let (status, body) = h
        .call(
            Method::POST,
            &platform_path(h, PLATFORM_CREDENTIALS),
            &h.a,
            Some(h.a.admin),
            Some(smtp(name, host, password)),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    resource_id(&body)
}

async fn platform_fetched(h: &Harness, id: &str) -> Value {
    let (status, body) = h
        .get(
            &platform_path(h, &format!("{PLATFORM_CREDENTIALS}/{id}")),
            &h.a,
            h.a.admin,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body
}

/// Writes the platform value `key` through the platform settings route (an update when it has
/// one).
pub(super) async fn platform_value(h: &Harness, key: &str, value: Value) -> (StatusCode, Value) {
    let body =
        json!({"data": {"type": "setting-values", "attributes": {"scope": "platform", "key": key, "value": value}}});
    let values = platform_path(h, "setting-values");
    let (status, answer) = h.call(Method::POST, &values, &h.a, Some(h.a.admin), Some(body)).await;
    if status != StatusCode::CONFLICT {
        return (status, answer);
    }
    let id = answer["errors"][0]["meta"]["id"].as_str().unwrap().to_owned();
    let body = json!({"data": {"type": "setting-values", "id": id, "attributes": {"value": value}}});
    h.call(
        Method::PATCH,
        &format!("{values}/{id}"),
        &h.a,
        Some(h.a.admin),
        Some(body),
    )
    .await
}

async fn platform_set(h: &Harness, key: &str, value: Value) {
    let (status, body) = platform_value(h, key, value).await;
    assert!(status.is_success(), "{key}: {body}");
}

/// The relay settings `notify.smtp` reads.
async fn relay(h: &Harness, host: &str, tls: &str, credential: Option<&str>) {
    platform_set(h, "notify.smtp.host", json!(host)).await;
    platform_set(h, "notify.smtp.tls", json!(tls)).await;
    platform_set(h, "notify.smtp.credential", json!(credential)).await;
}

/// One capability read: status, `Cache-Control`, body.
async fn smtp_read(h: &Harness) -> (StatusCode, Option<String>, Value) {
    let response = h
        .http
        .post(h.running.url(SMTP_READ))
        .bearer_auth(TOKEN)
        .header("content-type", "application/json")
        .body("{}")
        .send()
        .await
        .unwrap();
    let cache = response
        .headers()
        .get("cache-control")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let (status, body) = read(response).await;
    (status, cache, body)
}

/// Reads until the answer is `status` (the settings reach the process by broadcast).
async fn smtp_read_until(h: &Harness, status: StatusCode, code_of: Option<&str>) -> Value {
    let mut last = Value::Null;
    for _ in 0..100 {
        let (got, _, body) = smtp_read(h).await;
        if got == status && code_of.is_none_or(|c| code(&body) == c) {
            return body;
        }
        last = json!({"status": got.as_u16(), "body": body});
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("never {status} {code_of:?}: {last}");
}

/// C11: the platform credentials refuse a PAT in core too (behind the edge's
/// `pat-no-session-only`), and anyone but a platform admin.
#[sqlx::test(migrations = false)]
async fn platform_credentials_refuse_a_pat_in_core_too(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let id = platform_created(&h, "relay", "smtp.example.com", Some("relayPassword1")).await;
    let collection = platform_path(&h, PLATFORM_CREDENTIALS);
    let one = platform_path(&h, &format!("{PLATFORM_CREDENTIALS}/{id}"));
    let tests = platform_path(&h, "platform-credential-tests");
    let forbidden = StatusCode::FORBIDDEN;
    for (method, path, body) in [
        (Method::GET, &collection, None),
        (Method::GET, &one, None),
        (Method::POST, &collection, Some(smtp("other", "smtp.example.com", None))),
        (
            Method::PATCH,
            &one,
            Some(json!({"data": {"type": PLATFORM_CREDENTIALS, "id": id, "attributes": {"description": "x"}}})),
        ),
        (Method::DELETE, &one, None),
        (Method::GET, &tests, None),
        (
            Method::POST,
            &tests,
            Some(test_body("platform-credential-tests", PLATFORM_CREDENTIALS, &id)),
        ),
    ] {
        let (status, answer) = pat(&h, method.clone(), path, &h.a, h.a.admin, body.clone()).await;
        assert_eq!(status, forbidden, "{method} {path} by a PAT: {answer}");
        let theirs = path.replacen(h.a.slug, h.b.slug, 1);
        let (status, answer) = h.call(method.clone(), &theirs, &h.b, Some(h.b.admin), body).await;
        assert_eq!(status, forbidden, "{method} {theirs} by a tenant admin: {answer}");
    }
    let (status, list) = h.get(&collection, &h.a, h.a.admin).await;
    assert_eq!(status, StatusCode::OK, "{list}");
    let row = &list["data"][0];
    assert_eq!(row["attributes"]["name"], json!("relay"), "{list}");
    assert_eq!(row["attributes"]["secretSet"], json!(true), "{list}");
    assert!(!list.to_string().contains("relayPassword1"), "{list}");
    let (status, body) = h
        .call(
            Method::POST,
            &collection,
            &h.a,
            Some(h.a.admin),
            Some(json!({"data": {"type": PLATFORM_CREDENTIALS, "attributes": {
                "name": "gh", "credentialType": "github-token",
                "properties": properties("acme/site")}}})),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["errors"][0]["code"], json!("credentialTypeNotAllowed"), "{body}");
}

/// C12, G1, G2: `notify.smtp.credential` must name an `smtp-login` platform credential, and the
/// credential it names cannot be deleted (`409 IN_USE`) until it names another.
#[sqlx::test(migrations = false)]
async fn a_platform_credential_named_by_notify_smtp_credential_is_in_use(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let h = Harness::new(pool, connect).await;
    let id = platform_created(&h, "relay", "smtp.example.com", Some("relayPassword2")).await;
    let (status, body) = platform_value(&h, "notify.smtp.credential", json!("missing")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    platform_set(&h, "notify.smtp.credential", json!("relay")).await;
    let one = platform_path(&h, &format!("{PLATFORM_CREDENTIALS}/{id}"));
    let (status, body) = h.call(Method::DELETE, &one, &h.a, Some(h.a.admin), None).await;
    assert_eq!((status, code(&body)), (StatusCode::CONFLICT, "IN_USE"), "{body}");
    platform_set(&h, "notify.smtp.credential", Value::Null).await;
    let (status, body) = h.call(Method::DELETE, &one, &h.a, Some(h.a.admin), None).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
}

/// C13: the capability opens only the credential `notify.smtp.credential` names.
#[sqlx::test(migrations = false)]
async fn reads_only_the_credential_its_setting_names(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    smtp_read_until(&h, StatusCode::UNPROCESSABLE_ENTITY, Some("CREDENTIAL_UNAVAILABLE")).await;
    platform_created(&h, "relay-a", "smtp.example.com", Some("passwordOfA")).await;
    platform_created(&h, "relay-b", "smtp.example.com", Some("passwordOfB")).await;
    relay(&h, "smtp.example.com", "starttls", Some("relay-b")).await;
    let body = smtp_read_until(&h, StatusCode::OK, None).await;
    assert_eq!(
        body,
        json!({"credential": "relay-b", "credentialType": "smtp-login",
            "properties": {"host": "smtp.example.com", "username": "relay-user"},
            "secret": {"password": "passwordOfB"}})
    );
    // The wrong token is 401; another capability is 404.
    let (status, _) = h
        .internal(Method::POST, SMTP_READ, Some("wrong"), Some(json!({})))
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _) = h
        .internal(
            Method::POST,
            "/internal/vault/capabilities/other/reads",
            Some(TOKEN),
            Some(json!({})),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

/// C13: a credential of another type is `CREDENTIAL_UNAVAILABLE`.
#[sqlx::test(migrations = false)]
async fn refuses_another_type(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let id = platform_created(&h, "relay", "smtp.example.com", Some("typedPassword")).await;
    relay(&h, "smtp.example.com", "tls", Some("relay")).await;
    smtp_read_until(&h, StatusCode::OK, None).await;
    // Only a row edited behind the API can hold another type.
    h.tdb
        .run_as_platform(&format!(
            "UPDATE platform_credential SET credential_type = 'github-token' WHERE id = '{id}'"
        ))
        .await;
    let body = smtp_read_until(&h, StatusCode::UNPROCESSABLE_ENTITY, Some("CREDENTIAL_UNAVAILABLE")).await;
    assert!(!body.to_string().contains("typedPassword"), "{body}");
}

/// C13: an inactive credential is `CREDENTIAL_UNAVAILABLE`.
#[sqlx::test(migrations = false)]
async fn refuses_an_inactive_credential(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let id = platform_created(&h, "relay", "smtp.example.com", Some("inactivePassword")).await;
    relay(&h, "smtp.example.com", "starttls", Some("relay")).await;
    smtp_read_until(&h, StatusCode::OK, None).await;
    let (status, body) = h
        .call(
            Method::PATCH,
            &platform_path(&h, &format!("{PLATFORM_CREDENTIALS}/{id}")),
            &h.a,
            Some(h.a.admin),
            Some(json!({"data": {"type": PLATFORM_CREDENTIALS, "id": id, "attributes": {"active": false}}})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(attributes(&body)["secretSet"], json!(true), "{body}");
    smtp_read_until(&h, StatusCode::UNPROCESSABLE_ENTITY, Some("CREDENTIAL_UNAVAILABLE")).await;
}

/// C14: a credential bound to another host is `CREDENTIAL_BINDING_MISMATCH`; the comparison is
/// normalized; a transport without TLS is `CREDENTIAL_NEEDS_TLS`.
#[sqlx::test(migrations = false)]
async fn refuses_a_destination_mismatch(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    platform_created(&h, "relay", "smtp.example.com", Some("boundPassword")).await;
    relay(&h, "other.example.com", "starttls", Some("relay")).await;
    smtp_read_until(
        &h,
        StatusCode::UNPROCESSABLE_ENTITY,
        Some("CREDENTIAL_BINDING_MISMATCH"),
    )
    .await;
    platform_set(&h, "notify.smtp.host", json!("SMTP.Example.com.")).await;
    smtp_read_until(&h, StatusCode::OK, None).await;
    platform_set(&h, "notify.smtp.tls", json!("none")).await;
    let body = smtp_read_until(&h, StatusCode::UNPROCESSABLE_ENTITY, Some("CREDENTIAL_NEEDS_TLS")).await;
    assert!(!body.to_string().contains("boundPassword"), "{body}");
}

/// C13: a read sets `lastUsedAt`, at most once a minute.
#[sqlx::test(migrations = false)]
async fn sets_last_used_at_at_most_once_a_minute(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let id = platform_created(&h, "relay", "smtp.example.com", Some("usedPassword")).await;
    assert_eq!(attributes(&platform_fetched(&h, &id).await)["lastUsedAt"], Value::Null);
    relay(&h, "smtp.example.com", "starttls", Some("relay")).await;
    smtp_read_until(&h, StatusCode::OK, None).await;
    let first = attributes(&platform_fetched(&h, &id).await)["lastUsedAt"].clone();
    assert!(first.is_string(), "{first}");
    smtp_read_until(&h, StatusCode::OK, None).await;
    assert_eq!(attributes(&platform_fetched(&h, &id).await)["lastUsedAt"], first);
    h.tdb
        .run_as_platform(&format!(
            "UPDATE platform_credential_state SET last_used_at = last_used_at - interval '61 seconds' \
             WHERE credential_id = '{id}'"
        ))
        .await;
    let moved = attributes(&platform_fetched(&h, &id).await)["lastUsedAt"].clone();
    smtp_read_until(&h, StatusCode::OK, None).await;
    let third = attributes(&platform_fetched(&h, &id).await)["lastUsedAt"].clone();
    assert_ne!(third, moved);
    assert!(third.as_str() > moved.as_str(), "{third} {moved}");
}

/// C14: the answer is `Cache-Control: no-store` and its secret reaches no log line or span.
#[sqlx::test(migrations = false)]
async fn notify_smtp_answer_is_no_store_and_unlogged(pool: PgPoolOptions, connect: PgConnectOptions) {
    let lines = Lines::default();
    let _guard = tracing::subscriber::set_default(tracing_subscriber::registry().with(lines.clone()));
    let h = Harness::new(pool, connect).await;
    let canary = "smtpPasswordCanary6Tn";
    platform_created(&h, "relay", "smtp.example.com", Some(canary)).await;
    relay(&h, "smtp.example.com", "starttls", Some("relay")).await;
    smtp_read_until(&h, StatusCode::OK, None).await;
    let (status, cache, body) = smtp_read(&h).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(cache.as_deref(), Some("no-store"));
    assert_eq!(body["secret"]["password"], json!(canary));
    let lines = lines.0.lock().unwrap();
    assert!(!lines.is_empty());
    assert!(lines.iter().all(|line| !line.contains(canary)));
}

/// The platform audit entries of `credential`, oldest first, once `expected` arrived.
async fn platform_audited(h: &Harness, credential: &str, expected: usize) -> Vec<(String, Value)> {
    let mut admin = h.tdb.admin().await;
    let mut rows: Vec<(String, Value)> = Vec::new();
    for _ in 0..150 {
        rows = sqlx::query_as(
            "SELECT event_type, details FROM platform_audit_event WHERE target_id = $1 \
             AND event_type LIKE 'platform-credential.%' ORDER BY occurred_at, id",
        )
        .bind(credential)
        .fetch_all(&mut admin)
        .await
        .unwrap();
        if rows.len() >= expected {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    rows
}

/// C19: reads are audited once per window (`vault.read-audit-window-seconds`): the first read is
/// a `platform-credential.read` entry, and the window closes with one carrying `repeats` (the
/// reads after the first); the next read opens a new window.
#[sqlx::test(migrations = false)]
async fn capability_reads_are_audited_once_per_window_with_repeats(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let id = platform_created(&h, "relay", "smtp.example.com", Some("windowPassword")).await;
    relay(&h, "smtp.example.com", "starttls", Some("relay")).await;
    smtp_read_until(&h, StatusCode::OK, None).await;
    for _ in 0..2 {
        let (status, _, body) = smtp_read(&h).await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }
    // Created, secret set, and the window's first read: wait for all three, or a slow runner
    // reads the rows before the read's audit entry lands.
    let rows = platform_audited(&h, &id, 3).await;
    let reads: Vec<&Value> = rows
        .iter()
        .filter(|(t, _)| t == "platform-credential.read")
        .map(|(_, d)| d)
        .collect();
    assert_eq!(reads.len(), 1, "{rows:?}");
    assert_eq!(reads[0]["capability"], json!("notify.smtp"));
    assert_eq!(reads[0]["consumer"], json!("kn-notify"));
    assert_eq!(reads[0]["coalescing"]["phase"], json!("first"));
    // The window ends: the next read closes it and opens another.
    h.tdb
        .run_as_platform("UPDATE platform_credential_read_window SET ends_at = clock_timestamp() - interval '1 second'")
        .await;
    let (status, _, body) = smtp_read(&h).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    // The three above, the closed window and the new window's first read.
    let rows = platform_audited(&h, &id, 5).await;
    let reads: Vec<&Value> = rows
        .iter()
        .filter(|(t, _)| t == "platform-credential.read")
        .map(|(_, d)| d)
        .collect();
    assert_eq!(reads.len(), 3, "{rows:?}");
    let closed = reads
        .iter()
        .find(|d| d["coalescing"]["phase"] == json!("closed"))
        .unwrap();
    assert_eq!(closed["repeats"], json!(2), "{rows:?}");
    assert_eq!(closed["coalescing"]["windowId"], reads[0]["coalescing"]["windowId"]);
    assert_eq!(
        reads
            .iter()
            .filter(|d| d["coalescing"]["phase"] == json!("first"))
            .count(),
        2
    );
    assert!(!format!("{rows:?}").contains("windowPassword"));
}

/// A stand-in native module under `/modules/<id>`: its `POST /credential-tests/{type}` answers
/// `answer` and records the request's headers and body.
async fn native_stand_in(module_id: &str, answer: Value) -> (String, Arc<Mutex<Vec<Value>>>) {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let bodies = seen.clone();
    let app = axum::Router::new().route(
        &format!("/modules/{module_id}/credential-tests/{{type}}"),
        axum::routing::post(
            move |axum::extract::Path(kind): axum::extract::Path<String>,
                  headers: axum::http::HeaderMap,
                  body: axum::Json<Value>| {
                let (bodies, answer) = (bodies.clone(), answer.clone());
                async move {
                    let header = |name: &str| headers.get(name).and_then(|v| v.to_str().ok()).map(str::to_owned);
                    bodies.lock().unwrap().push(json!({
                        "type": kind,
                        "authorization": header("authorization"),
                        "accessToken": header("kn-access-token"),
                        "body": body.0,
                    }));
                    axum::Json(answer)
                }
            },
        ),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (format!("http://{addr}/modules/{module_id}"), seen)
}

fn assertion_claims(authorization: &Value) -> Value {
    use base64::Engine as _;
    let token = authorization.as_str().unwrap().strip_prefix("Bearer ").unwrap();
    let payload = token.split('.').nth(1).unwrap();
    serde_json::from_slice(
        &base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(payload)
            .unwrap(),
    )
    .unwrap()
}

/// Kn-dev spec p4/07 C15, C23 (spec p3/05 C15, C17, C19): a platform `smtp-login` test is its
/// owner's, a native module: a platform-scope native call `POST {address}/credential-tests/smtp-login`
/// signed for `kn-native://kn-notify` (no tenant claim, no access token, not the internal
/// token), with the properties and the opened secret, recorded with its code and audited
/// `platform-credential.tested`, the secret never in the log or the audit.
#[sqlx::test(migrations = false)]
async fn a_native_owner_tests_its_type(pool: PgPoolOptions, connect: PgConnectOptions) {
    let lines = Lines::default();
    let _guard = tracing::subscriber::set_default(tracing_subscriber::registry().with(lines.clone()));
    let (address, seen) = native_stand_in(
        "kn-notify",
        json!({"status": "FAILED", "code": "REJECTED", "durationMs": 12}),
    )
    .await;
    let native = core_modules::native::NativeAddresses::of([("kn-notify", address.as_str())]).unwrap();
    let h = Harness::with_native(
        pool,
        connect,
        &[("platform.public-base-url", "\"https://platform.example.test\"")],
        native,
    )
    .await;
    let id = platform_created(&h, "relay", "smtp.example.com", Some("notifyPassword")).await;
    let tests = platform_path(&h, "platform-credential-tests");
    let (status, body) = h
        .call(
            Method::POST,
            &tests,
            &h.a,
            Some(h.a.admin),
            Some(test_body("platform-credential-tests", PLATFORM_CREDENTIALS, &id)),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(attributes(&body)["status"], json!("FAILED"), "{body}");
    assert_eq!(attributes(&body)["code"], json!("REJECTED"), "{body}");
    assert_eq!(attributes(&body)["testedBy"], Value::Null, "{body}");
    let seen = seen.lock().unwrap().clone();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0]["type"], json!("smtp-login"));
    assert_eq!(seen[0]["accessToken"], Value::Null);
    assert_ne!(seen[0]["authorization"], json!(format!("Bearer {TOKEN}")));
    let claims = assertion_claims(&seen[0]["authorization"]);
    assert_eq!(claims["aud"], json!("kn-native://kn-notify"), "{claims}");
    assert_eq!(claims["sub"], json!("kn-notify"), "{claims}");
    assert_eq!(claims["scope"], json!("platform"), "{claims}");
    assert_eq!(
        claims["htu"],
        json!("kn-native://kn-notify/credential-tests/smtp-login"),
        "{claims}"
    );
    assert!(
        claims.get("tenant_id").is_none() && claims.get("ath").is_none(),
        "{claims}"
    );
    assert_eq!(
        seen[0]["body"],
        json!({"credentialType": "smtp-login", "properties": {"host": "smtp.example.com", "username": "relay-user"},
            "secret": {"password": "notifyPassword"}, "timeoutMs": 10000})
    );
    let (status, list) = h.get(&tests, &h.a, h.a.admin).await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(list["data"][0]["id"], body["data"]["id"], "{list}");
    let credential = attributes(&platform_fetched(&h, &id).await).clone();
    assert_eq!(credential["lastTestCode"], json!("REJECTED"));
    let rows = platform_audited(&h, &id, 3).await;
    let tested: Vec<&(String, Value)> = rows.iter().filter(|(t, _)| t == "platform-credential.tested").collect();
    assert_eq!(tested.len(), 1, "{rows:?}");
    assert_eq!(tested[0].1, json!({"status": "FAILED", "code": "REJECTED"}));
    assert!(!format!("{rows:?}").contains("notifyPassword"));
    assert!(
        !lines.0.lock().unwrap().join("\n").contains("notifyPassword"),
        "the secret is never logged"
    );
}

/// C17, kn-dev spec p4/07 C17: an `smtp-login` test is `503` and records nothing while its owner
/// is not deployed natively: no native address here, or no native capability in its version.
#[sqlx::test(migrations = false)]
async fn an_smtp_test_without_kn_notify_is_unavailable(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let id = platform_created(&h, "relay", "smtp.example.com", Some("lonelyPassword")).await;
    let (status, body) = h
        .call(
            Method::POST,
            &platform_path(&h, "platform-credential-tests"),
            &h.a,
            Some(h.a.admin),
            Some(test_body("platform-credential-tests", PLATFORM_CREDENTIALS, &id)),
        )
        .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM platform_credential_test")
        .fetch_one(&mut h.tdb.admin().await)
        .await
        .unwrap();
    assert_eq!(rows, 0);
}

// Kn-dev spec p5/12 C7: `notify.relay`, the login to a tenant's own relay.

const RELAY_READ: &str = "/internal/vault/capabilities/notify.relay/reads";

/// Creates a tenant `smtp-login` credential as the tenant's admin: its id.
async fn tenant_smtp(h: &Harness, tenant: &T, name: &str, host: &str, password: &str) -> String {
    let body = json!({"data": {"type": CREDENTIALS, "attributes": {
        "name": name,
        "credentialType": "smtp-login",
        "properties": {"host": host, "username": "relay-user"},
        "secret": {"password": password},
    }}});
    let (status, body) = h
        .call(
            Method::POST,
            &collection_path(tenant),
            tenant,
            Some(tenant.admin),
            Some(body),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    resource_id(&body)
}

/// Writes the tenant value `key` (an update when it has one).
async fn tenant_set(h: &Harness, tenant: &T, key: &str, value: Value) {
    let values = format!("/{}/api/admin/setting-values", tenant.slug);
    let body =
        json!({"data": {"type": "setting-values", "attributes": {"scope": "tenant", "key": key, "value": value}}});
    let (status, answer) = h
        .call(Method::POST, &values, tenant, Some(tenant.admin), Some(body))
        .await;
    if status == StatusCode::CONFLICT {
        let id = answer["errors"][0]["meta"]["id"].as_str().unwrap().to_owned();
        let body = json!({"data": {"type": "setting-values", "id": id, "attributes": {"value": value}}});
        let (status, answer) = h
            .call(
                Method::PATCH,
                &format!("{values}/{id}"),
                tenant,
                Some(tenant.admin),
                Some(body),
            )
            .await;
        assert!(status.is_success(), "{key}: {answer}");
        return;
    }
    assert!(status.is_success(), "{key}: {answer}");
}

/// The tenant relay settings `notify.relay` reads.
async fn tenant_relay(h: &Harness, tenant: &T, host: &str, credential: Option<&str>) {
    tenant_set(h, tenant, "notify.relay.host", json!(host)).await;
    tenant_set(h, tenant, "notify.relay.credential", json!(credential)).await;
}

/// One `notify.relay` read with `body`: status, `Cache-Control`, body.
async fn relay_read_with(h: &Harness, body: &Value) -> (StatusCode, Option<String>, Value) {
    let response = h
        .http
        .post(h.running.url(RELAY_READ))
        .bearer_auth(TOKEN)
        .header("content-type", "application/json")
        .body(body.to_string())
        .send()
        .await
        .unwrap();
    let cache = response
        .headers()
        .get("cache-control")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let (status, body) = read(response).await;
    (status, cache, body)
}

/// Reads `tenant`'s relay login until the answer is `status` (settings arrive by broadcast).
async fn relay_read_until(h: &Harness, tenant: &T, status: StatusCode, code_of: Option<&str>) -> Value {
    let mut last = Value::Null;
    for _ in 0..100 {
        let (got, _, body) = relay_read_with(h, &json!({"tenantId": tenant.uuid()})).await;
        if got == status && code_of.is_none_or(|c| code(&body) == c) {
            return body;
        }
        last = json!({"status": got.as_u16(), "body": body});
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("never {status} {code_of:?}: {last}");
}

/// C7: the read opens the tenant credential `notify.relay.credential` names, and only in that
/// tenant; unset settings are `CREDENTIAL_UNAVAILABLE`; a read sets `lastUsedAt`.
#[sqlx::test(migrations = false)]
async fn notify_relay_opens_the_named_tenant_credential(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    relay_read_until(
        &h,
        &h.b,
        StatusCode::UNPROCESSABLE_ENTITY,
        Some("CREDENTIAL_UNAVAILABLE"),
    )
    .await;
    tenant_smtp(&h, &h.b, "relay-a", "smtp.example.com", "tenantPasswordA").await;
    let id = tenant_smtp(&h, &h.b, "relay-b", "smtp.example.com", "tenantPasswordB").await;
    // The other tenant's credential of the same name is never opened for this one.
    tenant_smtp(&h, &h.a, "relay-b", "smtp.example.com", "otherTenantPassword").await;
    tenant_set(&h, &h.b, "notify.relay.host", json!("smtp.example.com")).await;
    relay_read_until(
        &h,
        &h.b,
        StatusCode::UNPROCESSABLE_ENTITY,
        Some("CREDENTIAL_UNAVAILABLE"),
    )
    .await;
    tenant_set(&h, &h.b, "notify.relay.credential", json!("relay-b")).await;
    let body = relay_read_until(&h, &h.b, StatusCode::OK, None).await;
    assert_eq!(
        body,
        json!({"credential": "relay-b", "credentialType": "smtp-login",
            "properties": {"host": "smtp.example.com", "username": "relay-user"},
            "secret": {"password": "tenantPasswordB"}})
    );
    assert!(attributes(&fetched(&h, &h.b, &id).await)["lastUsedAt"].is_string());
    // Tenant A names nothing.
    relay_read_until(
        &h,
        &h.a,
        StatusCode::UNPROCESSABLE_ENTITY,
        Some("CREDENTIAL_UNAVAILABLE"),
    )
    .await;
    let (status, _) = h
        .internal(
            Method::POST,
            RELAY_READ,
            Some("wrong"),
            Some(json!({"tenantId": h.b.uuid()})),
        )
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

/// C7 (4): a credential bound to another host is `CREDENTIAL_BINDING_MISMATCH`, normalized;
/// another type or an inactive credential is `CREDENTIAL_UNAVAILABLE`.
#[sqlx::test(migrations = false)]
async fn notify_relay_refuses_a_binding_mismatch(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let id = tenant_smtp(&h, &h.b, "relay", "smtp.example.com", "boundTenantPassword").await;
    tenant_relay(&h, &h.b, "other.example.com", Some("relay")).await;
    let body = relay_read_until(
        &h,
        &h.b,
        StatusCode::UNPROCESSABLE_ENTITY,
        Some("CREDENTIAL_BINDING_MISMATCH"),
    )
    .await;
    assert!(!body.to_string().contains("boundTenantPassword"), "{body}");
    tenant_set(&h, &h.b, "notify.relay.host", json!("SMTP.Example.com.")).await;
    relay_read_until(&h, &h.b, StatusCode::OK, None).await;
    patched(&h, &h.b, &id, json!({"active": false})).await;
    relay_read_until(
        &h,
        &h.b,
        StatusCode::UNPROCESSABLE_ENTITY,
        Some("CREDENTIAL_UNAVAILABLE"),
    )
    .await;
}

/// C7 (1): an unknown tenant or one that is not `ACTIVE` is `CREDENTIAL_UNAVAILABLE`.
#[sqlx::test(migrations = false)]
async fn notify_relay_refuses_an_inactive_or_suspended_tenant(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    tenant_smtp(&h, &h.b, "relay", "smtp.example.com", "suspendedPassword").await;
    tenant_relay(&h, &h.b, "smtp.example.com", Some("relay")).await;
    relay_read_until(&h, &h.b, StatusCode::OK, None).await;
    let (status, _, body) = relay_read_with(&h, &json!({"tenantId": Uuid::now_v7()})).await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::UNPROCESSABLE_ENTITY, "CREDENTIAL_UNAVAILABLE"),
        "{body}"
    );
    let suspend = json!({"data": {"type": "tenants", "id": h.b.uuid(), "attributes": {"status": "SUSPENDED"}}});
    let admin = format!("/{}/api/admin/tenants/{}", h.a.slug, h.b.uuid());
    let (status, answer) = h
        .call(Method::PATCH, &admin, &h.a, Some(h.a.admin), Some(suspend))
        .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    let body = relay_read_until(
        &h,
        &h.b,
        StatusCode::UNPROCESSABLE_ENTITY,
        Some("CREDENTIAL_UNAVAILABLE"),
    )
    .await;
    assert!(!body.to_string().contains("suspendedPassword"), "{body}");
}

/// C7: the answer is `Cache-Control: no-store`, and its secret reaches no log line or span.
#[sqlx::test(migrations = false)]
async fn notify_relay_answer_is_no_store_and_unlogged(pool: PgPoolOptions, connect: PgConnectOptions) {
    let lines = Lines::default();
    let _guard = tracing::subscriber::set_default(tracing_subscriber::registry().with(lines.clone()));
    let h = Harness::new(pool, connect).await;
    let canary = "relayPasswordCanary9Qx";
    tenant_smtp(&h, &h.b, "relay", "smtp.example.com", canary).await;
    tenant_relay(&h, &h.b, "smtp.example.com", Some("relay")).await;
    relay_read_until(&h, &h.b, StatusCode::OK, None).await;
    let (status, cache, body) = relay_read_with(&h, &json!({"tenantId": h.b.uuid()})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(cache.as_deref(), Some("no-store"));
    assert_eq!(body["secret"]["password"], json!(canary));
    let (status, cache, _) = relay_read_with(&h, &json!({"tenantId": Uuid::now_v7()})).await;
    assert_eq!(
        (status, cache.as_deref()),
        (StatusCode::UNPROCESSABLE_ENTITY, Some("no-store"))
    );
    let lines = lines.0.lock().unwrap();
    assert!(!lines.is_empty());
    assert!(lines.iter().all(|line| !line.contains(canary)));
}

/// C7, spec p3/05 C19: reads are audited `vault-credential.read` in the tenant, capability
/// `notify.relay`, consumer `kn-notify`, once per window with `repeats`.
#[sqlx::test(migrations = false)]
async fn notify_relay_reads_are_audited_in_the_tenant(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let id = tenant_smtp(&h, &h.b, "relay", "smtp.example.com", "auditedRelayPassword").await;
    tenant_relay(&h, &h.b, "smtp.example.com", Some("relay")).await;
    relay_read_until(&h, &h.b, StatusCode::OK, None).await;
    let (status, _, body) = relay_read_with(&h, &json!({"tenantId": h.b.uuid()})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let reads = |rows: &[(String, Value)]| -> Vec<Value> {
        rows.iter()
            .filter(|(t, _)| t == "vault-credential.read")
            .map(|(_, d)| d.clone())
            .collect()
    };
    // `created` and `secret-set`, then the read: the read's row is written after the answer, so
    // waiting for two rows could stop before it.
    let rows = audited(&h, &h.b, &id, 3).await;
    let first = reads(&rows);
    assert_eq!(first.len(), 1, "{rows:?}");
    assert_eq!(first[0]["capability"], json!("notify.relay"));
    assert_eq!(first[0]["consumer"], json!("kn-notify"));
    assert_eq!(first[0]["coalescing"]["phase"], json!("first"));
    h.tdb
        .run_as_platform("UPDATE credential_read_window SET ends_at = clock_timestamp() - interval '1 second'")
        .await;
    let (status, _, body) = relay_read_with(&h, &json!({"tenantId": h.b.uuid()})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    // The old window's `closed` and the new window's `first` are delivered separately, in either
    // order: wait for both.
    let rows = audited(&h, &h.b, &id, 5).await;
    let all = reads(&rows);
    let closed = all
        .iter()
        .find(|d| d["coalescing"]["phase"] == json!("closed"))
        .unwrap_or_else(|| panic!("{rows:?}"));
    assert_eq!(closed["repeats"], json!(1), "{rows:?}");
    assert!(!format!("{rows:?}").contains("auditedRelayPassword"));
    // Nothing reaches the platform log.
    assert!(platform_audited(&h, &id, 0).await.is_empty());
}

/// C7: the caller names the tenant only: a credential name, another member or no tenant is
/// `400 INVALID_PAYLOAD`, and the named credential is still the setting's.
#[sqlx::test(migrations = false)]
async fn notify_relay_takes_no_credential_name(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    tenant_smtp(&h, &h.b, "relay", "smtp.example.com", "namedPassword").await;
    tenant_smtp(&h, &h.b, "chosen", "smtp.example.com", "chosenPassword").await;
    tenant_relay(&h, &h.b, "smtp.example.com", Some("relay")).await;
    relay_read_until(&h, &h.b, StatusCode::OK, None).await;
    for body in [
        json!({"tenantId": h.b.uuid(), "credential": "chosen"}),
        json!({"tenantId": h.b.uuid(), "name": "chosen"}),
        json!({}),
        json!({"tenantId": "not-a-uuid"}),
    ] {
        let (status, cache, answer) = relay_read_with(&h, &body).await;
        assert_eq!(
            (status, code(&answer)),
            (StatusCode::BAD_REQUEST, "INVALID_PAYLOAD"),
            "{body}"
        );
        assert_eq!(cache.as_deref(), Some("no-store"));
        assert!(!answer.to_string().contains("Password"), "{answer}");
    }
    let body = relay_read_until(&h, &h.b, StatusCode::OK, None).await;
    assert_eq!(body["credential"], json!("relay"));
}

/// Kn-dev spec p5/12 C11: a tenant `smtp-login` test is a tenant-scope native call of
/// kn-notify's `POST /credential-tests/smtp-login`: the tenant's id and slug in the claims, no
/// access token, the properties and the opened secret; recorded on the tenant's test log.
#[sqlx::test(migrations = false)]
async fn a_tenant_smtp_login_test_is_a_tenant_native_call(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (address, seen) =
        native_stand_in("kn-notify", json!({"status": "PASSED", "code": "OK", "durationMs": 7})).await;
    let native = core_modules::native::NativeAddresses::of([("kn-notify", address.as_str())]).unwrap();
    let h = Harness::with_native(
        pool,
        connect,
        &[("platform.public-base-url", "\"https://platform.example.test\"")],
        native,
    )
    .await;
    let id = tenant_smtp(&h, &h.b, "relay", "smtp.example.com", "tenantTestPassword").await;
    let body = tested(&h, &h.b, &id).await;
    assert_eq!(attributes(&body)["code"], json!("OK"), "{body}");
    let seen = seen.lock().unwrap().clone();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0]["type"], json!("smtp-login"));
    assert_eq!(seen[0]["accessToken"], Value::Null);
    let claims = assertion_claims(&seen[0]["authorization"]);
    assert_eq!(claims["aud"], json!("kn-native://kn-notify"), "{claims}");
    assert_ne!(claims["scope"], json!("platform"), "{claims}");
    assert_eq!(claims["tenant_id"], json!(h.b.uuid().to_string()), "{claims}");
    assert_eq!(claims["tenant_slug"], json!(h.b.slug), "{claims}");
    assert_eq!(
        claims["htu"],
        json!("kn-native://kn-notify/credential-tests/smtp-login"),
        "{claims}"
    );
    assert_eq!(
        seen[0]["body"]["properties"],
        json!({"host": "smtp.example.com", "username": "relay-user"})
    );
    assert_eq!(seen[0]["body"]["secret"], json!({"password": "tenantTestPassword"}));
}

/// C19, idle: with no open read window, `next_deadline` is `None` (not a deadline due now) and
/// the closer sleeps its longest wait between passes. A closer that re-polled at once would run
/// hundreds of passes in the time this one runs a handful.
#[sqlx::test(migrations = false)]
async fn an_idle_closer_waits_between_passes(pool: PgPoolOptions, connect: PgConnectOptions) {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let h = Harness::new(pool, connect).await;
    h.tdb
        .run_as_platform("DELETE FROM platform_credential_read_window")
        .await;
    let mut tx = h.db.begin_platform("test: next deadline").await.unwrap();
    assert_eq!(crate::vault::store::next_deadline(&mut tx).await.unwrap(), None);
    tx.commit().await.unwrap();

    let passes = Arc::new(AtomicUsize::new(0));
    let counted = passes.clone();
    let longest = kn_config::Live::from_fn(move || {
        counted.fetch_add(1, Ordering::SeqCst);
        Duration::from_millis(200)
    });
    let cancel = tokio_util::sync::CancellationToken::new();
    let closer = tokio::spawn(crate::vault::capability::close_windows_every(
        h.db.clone(),
        h.emitter.clone(),
        longest,
        cancel.clone(),
    ));
    let idle = Duration::from_millis(1100);
    tokio::time::sleep(idle).await;
    cancel.cancel();
    closer.await.unwrap();
    // 1100 ms / 200 ms: six passes, the first at once; one more for scheduling slack.
    let passes = passes.load(Ordering::SeqCst);
    assert!((1..=7).contains(&passes), "{passes} passes in {idle:?}");
}

// ---- Kn-dev spec p5/17 C18: the generic `module.platform-credential` read ----

const MODULE_READ: &str = "/internal/vault/capabilities/module.platform-credential/reads";

/// One `module.platform-credential` read of `credential` for `module` with `token`: status,
/// `Cache-Control`, body.
async fn module_read(
    h: &Harness,
    token: Option<&str>,
    module: &str,
    credential: &str,
) -> (StatusCode, Option<String>, Value) {
    let mut request = h
        .http
        .post(h.running.url(MODULE_READ))
        .header("content-type", "application/json")
        .body(json!({"module": module, "credential": credential}).to_string());
    if let Some(token) = token {
        request = request.bearer_auth(token);
    }
    let response = request.send().await.unwrap();
    let cache = response
        .headers()
        .get("cache-control")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let (status, body) = read(response).await;
    (status, cache, body)
}

/// C18: a distribution module (kn-notify, whose `smtp-login` type is `owner: module:kn-notify`
/// and allows the platform scope) reads its own type's platform credential by name, `no-store`,
/// audited; another module asking for the same credential is `404`, and so is an unknown name.
#[sqlx::test(migrations = false)]
async fn module_platform_credential_answers_only_the_modules_own_type(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    platform_created(&h, "module-login", "smtp.example.com", Some("modulePassword1")).await;
    let (status, cache, body) = module_read(&h, Some(TOKEN), "kn-notify", "module-login").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(cache.as_deref(), Some("no-store"));
    assert_eq!(
        body,
        json!({"credential": "module-login", "credentialType": "smtp-login",
            "properties": {"host": "smtp.example.com", "username": "relay-user"},
            "secret": {"password": "modulePassword1"}})
    );
    // A distribution module whose types do not include `smtp-login` (kn-edge, core's index).
    for (module, credential) in [("kn-edge", "module-login"), ("kn-notify", "missing")] {
        let (status, cache, body) = module_read(&h, Some(TOKEN), module, credential).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{module} {credential}: {body}");
        assert_eq!(cache.as_deref(), Some("no-store"));
        assert_eq!(code(&body), "NOT_FOUND", "{body}");
        assert!(!body.to_string().contains("modulePassword1"), "{body}");
    }
    // The read is audited as the module's, never with the value.
    let mut admin = h.tdb.admin().await;
    let consumers: Vec<String> = sqlx::query_scalar(
        "SELECT consumer FROM platform_credential_read_window WHERE capability = 'module.platform-credential'",
    )
    .fetch_all(&mut admin)
    .await
    .unwrap();
    assert_eq!(consumers, ["module:kn-notify"]);
}

/// C18: a tenant credential is never answered, whatever its name or type, nor is a credential for
/// a module with no distribution version (none, or only another origin's), nor a malformed body.
#[sqlx::test(migrations = false)]
async fn tenant_scope_and_non_distribution_modules_are_404(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    // A tenant `smtp-login` credential of the same name: the platform table only is read.
    let body = json!({"data": {"type": CREDENTIALS, "attributes": {
        "name": "tenant-login", "credentialType": "smtp-login",
        "properties": {"host": "smtp.example.com", "username": "relay-user"},
        "secret": {"password": "tenantPassword1"}}}});
    let (status, answer) = h
        .call(Method::POST, &collection_path(&h.b), &h.b, Some(h.b.admin), Some(body))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{answer}");
    let (status, _, body) = module_read(&h, Some(TOKEN), "kn-notify", "tenant-login").await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert!(!body.to_string().contains("tenantPassword1"), "{body}");
    platform_created(&h, "platform-login", "smtp.example.com", Some("platformPassword1")).await;
    // No distribution version of the module: not one at all, or withdrawn.
    let (status, _, body) = module_read(&h, Some(TOKEN), "acc-unknown", "platform-login").await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    h.tdb
        .run_as_platform("UPDATE module_version SET withdrawn = true WHERE module_id = 'kn-notify'")
        .await;
    let (status, _, body) = module_read(&h, Some(TOKEN), "kn-notify", "platform-login").await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert!(!body.to_string().contains("platformPassword1"), "{body}");
    h.tdb
        .run_as_platform("UPDATE module_version SET withdrawn = false WHERE module_id = 'kn-notify'")
        .await;
    let (status, _, body) = module_read(&h, Some(TOKEN), "kn-notify", "platform-login").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    // The body is exactly `{module, credential}`.
    let (status, body) = h
        .internal(
            Method::POST,
            MODULE_READ,
            Some(TOKEN),
            Some(json!({"module": "kn-notify", "credential": "platform-login", "tenantId": h.b.uuid()})),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
}

/// C18: without `KN_INTERNAL_TOKEN`, or with another one, the read is `401` with no body, before
/// anything is read.
#[sqlx::test(migrations = false)]
async fn needs_the_internal_token(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    platform_created(&h, "module-login", "smtp.example.com", Some("modulePassword1")).await;
    for token in [None, Some("wrong")] {
        let (status, _, body) = module_read(&h, token, "kn-notify", "module-login").await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
        assert!(!body.to_string().contains("modulePassword1"), "{body}");
    }
    let mut admin = h.tdb.admin().await;
    let windows: i64 = sqlx::query_scalar("SELECT count(*) FROM platform_credential_read_window")
        .fetch_one(&mut admin)
        .await
        .unwrap();
    assert_eq!(windows, 0);
}

// Kn-dev spec p5/06 C3: `identity.oidc-client`, the client secret of a tenant's OpenID Provider.

const OIDC_READ: &str = "/internal/vault/capabilities/identity.oidc-client/reads";

/// One `identity.oidc-client` read with `body`: status, `Cache-Control`, body.
async fn oidc_read_with(h: &Harness, body: &Value) -> (StatusCode, Option<String>, Value) {
    let response = h
        .http
        .post(h.running.url(OIDC_READ))
        .bearer_auth(TOKEN)
        .header("content-type", "application/json")
        .body(body.to_string())
        .send()
        .await
        .unwrap();
    let cache = response
        .headers()
        .get("cache-control")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let (status, body) = read(response).await;
    (status, cache, body)
}

/// Reads `provider` of `tenant`: status and body.
async fn oidc_read(h: &Harness, tenant: &T, provider: &str) -> (StatusCode, Value) {
    let (status, _, body) = oidc_read_with(h, &json!({"tenantId": tenant.uuid(), "provider": provider})).await;
    (status, body)
}

/// A ready provider `idp` of tenant B at a local issuer, its credential `idp-client` holding
/// `secret`, offered by the enabled method `idp-sign-in`: the harness, the issuer, the server's
/// routes and the credential's and provider's ids.
async fn offered_provider(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
    secret: &str,
) -> (Harness, String, crate::testing::ServedRoutes, String, String) {
    use super::oidc_providers::{
        document, issuer_server, oidc_credential, oidc_method, provider, provider_status, serve, with_issuer_host,
    };
    let (port, routes, _) = issuer_server().await;
    let h = with_issuer_host(pool, connect, port, &[]).await;
    let origin = format!("https://localhost:{port}");
    let issuer = format!("{origin}/idp");
    serve(&routes, "/idp", &document(&issuer, &format!("{origin}/idp")));
    let credential = oidc_credential(&h, &h.b, "idp-client", &issuer, "kn-client", secret).await;
    let id = provider(&h, &h.b, "idp", &issuer, "kn-client", "idp-client").await;
    provider_status(&h, &h.b, &id, "discovered").await;
    oidc_method(&h, &h.b, "idp-sign-in", "idp", json!({})).await;
    (h, issuer, routes, credential, id)
}

/// C3: the answer is the credential's name, type, binding and secret, `Cache-Control:
/// no-store`; the secret reaches no log line or span; a read sets `lastUsedAt`; a body that names
/// a credential, another member or a bad provider name is `400 INVALID_PAYLOAD`, `no-store` too;
/// a wrong token is `401`.
#[sqlx::test(migrations = false)]
async fn oidc_client_answer_is_no_store_and_unlogged(pool: PgPoolOptions, connect: PgConnectOptions) {
    let lines = Lines::default();
    let _guard = tracing::subscriber::set_default(tracing_subscriber::registry().with(lines.clone()));
    let canary = "oidcClientSecretCanary7Zq";
    let (h, issuer, _, credential, _) = offered_provider(pool, connect, canary).await;
    let (status, cache, body) = oidc_read_with(&h, &json!({"tenantId": h.b.uuid(), "provider": "idp"})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(cache.as_deref(), Some("no-store"));
    assert_eq!(
        body,
        json!({"credential": "idp-client", "credentialType": "oidc-client",
            "properties": {"issuer": issuer, "clientId": "kn-client"},
            "secret": {"clientSecret": canary}})
    );
    assert!(attributes(&fetched(&h, &h.b, &credential).await)["lastUsedAt"].is_string());
    for bad in [
        json!({"tenantId": h.b.uuid(), "provider": "idp", "credential": "idp-client"}),
        json!({"tenantId": h.b.uuid()}),
        json!({"tenantId": h.b.uuid(), "provider": "Not A Name"}),
        json!([h.b.uuid(), "idp"]),
        json!({"tenantId": "not-a-uuid", "provider": "idp"}),
    ] {
        let (status, cache, answer) = oidc_read_with(&h, &bad).await;
        assert_eq!(
            (status, code(&answer)),
            (StatusCode::BAD_REQUEST, "INVALID_PAYLOAD"),
            "{bad}: {answer}"
        );
        assert_eq!(cache.as_deref(), Some("no-store"));
        assert!(!answer.to_string().contains(canary), "{answer}");
    }
    let (status, _) = h
        .internal(
            Method::POST,
            OIDC_READ,
            Some("wrong"),
            Some(json!({"tenantId": h.b.uuid(), "provider": "idp"})),
        )
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let lines = lines.0.lock().unwrap();
    assert!(!lines.is_empty());
    assert!(lines.iter().all(|line| !line.contains(canary)));
}

/// C3 steps 1–4: an unknown tenant, another tenant, an unknown provider, a provider no enabled
/// method offers, a provider that is not ready and an inactive credential are each `422
/// CREDENTIAL_UNAVAILABLE`, and none answers the secret.
#[sqlx::test(migrations = false)]
async fn oidc_client_refuses_an_unready_or_unoffered_provider(pool: PgPoolOptions, connect: PgConnectOptions) {
    use super::oidc_providers::{oidc_credential, provider, provider_status};
    let secret = "unofferedSecret4Kp";
    let (h, issuer, routes, credential, _) = offered_provider(pool, connect, secret).await;
    assert_eq!(oidc_read(&h, &h.b, "idp").await.0, StatusCode::OK);
    let unavailable = |(status, body): (StatusCode, Value)| {
        assert_eq!(
            (status, code(&body)),
            (StatusCode::UNPROCESSABLE_ENTITY, "CREDENTIAL_UNAVAILABLE"),
            "{body}"
        );
        assert!(!body.to_string().contains(secret), "{body}");
    };
    let (status, _, body) = oidc_read_with(&h, &json!({"tenantId": Uuid::now_v7(), "provider": "idp"})).await;
    unavailable((status, body));
    unavailable(oidc_read(&h, &h.a, "idp").await);
    unavailable(oidc_read(&h, &h.b, "nobody").await);

    // Ready but offered by no method.
    let origin = issuer.trim_end_matches("/idp").to_owned();
    super::oidc_providers::serve(
        &routes,
        "/spare",
        &super::oidc_providers::document(&format!("{origin}/spare"), &origin),
    );
    oidc_credential(
        &h,
        &h.b,
        "spare-client",
        &format!("{origin}/spare"),
        "kn",
        "spareSecret1",
    )
    .await;
    let spare = provider(&h, &h.b, "spare", &format!("{origin}/spare"), "kn", "spare-client").await;
    provider_status(&h, &h.b, &spare, "discovered").await;
    unavailable(oidc_read(&h, &h.b, "spare").await);
    // Not ready: an issuer that answers no document.
    oidc_credential(&h, &h.b, "dark-client", &format!("{origin}/dark"), "kn", "darkSecret1").await;
    let dark = provider(&h, &h.b, "dark", &format!("{origin}/dark"), "kn", "dark-client").await;
    provider_status(&h, &h.b, &dark, "error").await;
    super::oidc_providers::oidc_method(&h, &h.b, "dark-sign-in", "dark", json!({})).await;
    unavailable(oidc_read(&h, &h.b, "dark").await);

    // The method disabled: not offered.
    let methods = format!("{}?filter[name]=idp-sign-in", api_path(&h.b, "auth-methods"));
    let (status, list) = h.get(&methods, &h.b, h.b.admin).await;
    assert_eq!(status, StatusCode::OK, "{list}");
    let method = list["data"][0]["id"].as_str().unwrap().to_owned();
    let (status, body) = h
        .patch(&h.b, h.b.admin, "auth-methods", &method, json!({"enabled": false}))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    unavailable(oidc_read(&h, &h.b, "idp").await);
    let (status, body) = h
        .patch(&h.b, h.b.admin, "auth-methods", &method, json!({"enabled": true}))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(oidc_read(&h, &h.b, "idp").await.0, StatusCode::OK);

    // The credential inactive.
    patched(&h, &h.b, &credential, json!({"active": false})).await;
    unavailable(oidc_read(&h, &h.b, "idp").await);
}

/// C3 step 5: after the provider's issuer changes, the credential bound to the old issuer is
/// `422 CREDENTIAL_BINDING_MISMATCH` once the new issuer is discovered; rebinding the credential
/// (with a new secret) reads again.
#[sqlx::test(migrations = false)]
async fn oidc_client_binding_mismatch_after_an_issuer_change(pool: PgPoolOptions, connect: PgConnectOptions) {
    use super::oidc_providers::{document, provider_status, serve};
    let (h, issuer, routes, credential, id) = offered_provider(pool, connect, "boundOidcSecret2").await;
    let moved = issuer.replace("/idp", "/moved");
    serve(&routes, "/moved", &document(&moved, &moved));
    let (status, body) = h
        .patch(&h.b, h.b.admin, "oidc-providers", &id, json!({"issuer": moved}))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    provider_status(&h, &h.b, &id, "discovered").await;
    let (status, body) = oidc_read(&h, &h.b, "idp").await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::UNPROCESSABLE_ENTITY, "CREDENTIAL_BINDING_MISMATCH"),
        "{body}"
    );
    assert!(!body.to_string().contains("boundOidcSecret2"), "{body}");
    patched(
        &h,
        &h.b,
        &credential,
        json!({"properties": {"issuer": moved, "clientId": "kn-client"}, "secret": {"clientSecret": "reboundSecret3"}}),
    )
    .await;
    let (status, body) = oidc_read(&h, &h.b, "idp").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["secret"]["clientSecret"], json!("reboundSecret3"));
}

/// C3, spec p3/05 C19: reads are audited `vault-credential.read` in the tenant, capability
/// `identity.oidc-client`, consumer `kn-identity`, once per window with `repeats`.
#[sqlx::test(migrations = false)]
async fn oidc_client_reads_are_audited_in_windows(pool: PgPoolOptions, connect: PgConnectOptions) {
    let (h, _, _, credential, _) = offered_provider(pool, connect, "auditedOidcSecret5").await;
    // Two reads in one window: one entry, and a repeat.
    assert_eq!(oidc_read(&h, &h.b, "idp").await.0, StatusCode::OK);
    assert_eq!(oidc_read(&h, &h.b, "idp").await.0, StatusCode::OK);
    let reads = |rows: &[(String, Value)]| -> Vec<Value> {
        rows.iter()
            .filter(|(t, _)| t == "vault-credential.read")
            .map(|(_, d)| d.clone())
            .collect()
    };
    let rows = audited(&h, &h.b, &credential, 3).await;
    let first = reads(&rows);
    assert_eq!(first.len(), 1, "{rows:?}");
    assert_eq!(first[0]["capability"], json!("identity.oidc-client"));
    assert_eq!(first[0]["consumer"], json!("kn-identity"));
    assert_eq!(first[0]["coalescing"]["phase"], json!("first"));
    h.tdb
        .run_as_platform("UPDATE credential_read_window SET ends_at = clock_timestamp() - interval '1 second'")
        .await;
    assert_eq!(oidc_read(&h, &h.b, "idp").await.0, StatusCode::OK);
    let rows = audited(&h, &h.b, &credential, 5).await;
    let all = reads(&rows);
    let closed = all
        .iter()
        .find(|d| d["coalescing"]["phase"] == json!("closed"))
        .unwrap_or_else(|| panic!("{rows:?}"));
    assert_eq!(closed["repeats"], json!(1), "{rows:?}");
    assert!(!format!("{rows:?}").contains("auditedOidcSecret5"));
    assert!(platform_audited(&h, &credential, 0).await.is_empty());
}

/// P6/14: only the registered tenant/application's public key is discoverable; an exact old
/// version can still be opened by the internal consumer after rotation, never by another tenant.
#[sqlx::test(migrations = false)]
async fn web_push_vapid_is_bound_to_tenant_app_version_and_pair(pool: PgPoolOptions, connect: PgConnectOptions) {
    use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
    const READ: &str = "/internal/vault/capabilities/notify.web-push/reads";
    const POINT: &str = "BGsX0fLhLEJH-Lzm5WOkQPJ3A32BLeszoPShOUXYmMKWT-NC4v4af5uO5-tKfA-eFivOM1drMV7Oy7ZAaDe_UfU";
    let h = Harness::new(pool, connect).await;
    let (status, app) = h.call(Method::POST, &api_path(&h.a,"connected-apps"), &h.a, Some(h.a.admin), Some(json!({"data":{"type":"connected-apps","attributes":{"name":"web-push-app","clientType":"public","grantTypes":["authorization_code"],"scopes":["openid"],"redirectUris":["https://app.example.test/cb"]}}}))).await;
    assert_eq!(status, StatusCode::CREATED, "{app}");
    let app_key = app["data"]["attributes"]["clientId"].as_str().unwrap();
    let mut scalar = [0; 32];
    scalar[31] = 1;
    let private = URL_SAFE_NO_PAD.encode(scalar);
    let props = json!({"appId":app_key,"origin":"https://app.example.test","keyVersion":"v1","publicKey":POINT,"contact":"mailto:push@example.test","state":"current"});
    let create_body = |name: &str, properties: Value, private_key: &str| json!({"data":{"type":"credentials","attributes":{"name":name,"credentialType":"web-push-vapid","properties":properties,"secret":{"privateKey":private_key}}}});
    let (status, body) = h
        .call(
            Method::POST,
            &collection_path(&h.b),
            &h.b,
            Some(h.b.admin),
            Some(create_body("foreign", props.clone(), &private)),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let (status, body) = h
        .call(
            Method::POST,
            &collection_path(&h.a),
            &h.a,
            Some(h.a.admin),
            Some(create_body(
                "wrong-key",
                props.clone(),
                &URL_SAFE_NO_PAD.encode([3; 32]),
            )),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let (status, body) = h
        .call(
            Method::POST,
            &collection_path(&h.a),
            &h.a,
            Some(h.a.admin),
            Some(create_body("web-vapid", props.clone(), &private)),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert!(!body.to_string().contains(&private));
    let id = resource_id(&body);
    let request = json!({"tenantId":h.a.uuid(),"appId":app_key});
    let (status, public) = h.internal(Method::POST, READ, Some(TOKEN), Some(request.clone())).await;
    assert_eq!(status, StatusCode::OK, "{public}");
    assert_eq!(public["properties"]["publicKey"], POINT);
    assert_eq!(public["secret"], json!({}));
    assert!(!public.to_string().contains(&private));
    verify_web_push_registry(&h, app_key, POINT).await;
    let (status, body) = h
        .internal(
            Method::POST,
            READ,
            Some(TOKEN),
            Some(json!({"tenantId":h.b.uuid(),"appId":app_key})),
        )
        .await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::UNPROCESSABLE_ENTITY, "CREDENTIAL_UNAVAILABLE")
    );
    let mut retiring = props.clone();
    retiring["state"] = json!("retiring");
    patched(&h, &h.a, &id, json!({"properties":retiring})).await;
    let (status, body) = h.internal(Method::POST, READ, Some(TOKEN), Some(request.clone())).await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::UNPROCESSABLE_ENTITY, "CREDENTIAL_UNAVAILABLE")
    );
    let versioned = json!({"tenantId":h.a.uuid(),"appId":app_key,"keyVersion":"v1"});
    let (status, secret) = h
        .internal(Method::POST, READ, Some(TOKEN), Some(versioned.clone()))
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(secret["secret"]["privateKey"], private);
    patched(&h, &h.a, &id, json!({"active":false})).await;
    let (status, body) = h.internal(Method::POST, READ, Some(TOKEN), Some(versioned)).await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::UNPROCESSABLE_ENTITY, "CREDENTIAL_UNAVAILABLE")
    );
    let (status, _) = h.internal(Method::POST, READ, Some("wrong"), Some(request)).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

/// The same real app/VAPID authority that backs discovery also backs protected storage. The
/// private notify migration runs against the existing fixture before the registry is used.
async fn verify_web_push_registry(h: &Harness, app: &str, point: &str) {
    use crate::vault::web_push_store::{self as registry, Error, Registration};
    use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
    use core_protection::{Owner, PURPOSE_VAULT};
    use core_vault::web_push::Subscription;
    let keys = crate::testing::test_field_keys();
    let directory = crate::protection::keys::attach(
        &keys,
        h.db.clone(),
        None,
        crate::protection::keys::ProviderConfig::from(|_| None).unwrap(),
    )
    .unwrap();
    let old = keys
        .current_dek(Owner::Tenant(h.a.uuid()), PURPOSE_VAULT)
        .await
        .unwrap();
    let before = crate::protection::vault::status_lines(&h.db, &keys, Some(h.a.slug))
        .await
        .unwrap();
    let count = |lines: &[crate::protection::vault::VaultStatusLine], kid: core_protection::DekId| {
        lines
            .iter()
            .filter(|line| line.key_id == kid.0.simple().to_string())
            .map(|line| line.rows)
            .sum::<i64>()
    };
    kn_db::migrate::run(
        &h.tdb.database(),
        &[kn_db::migrate::Migrations::new(
            "notify",
            sqlx::migrate!("../../../kn-notify/crates/kn-notify/migrations"),
        )],
        &[],
        &kn_db::DbOptions::default(),
    )
    .await
    .unwrap();
    let endpoint = "https://push.example.test/capability-token";
    let auth = URL_SAFE_NO_PAD.encode([9; 16]);
    let subscription = Subscription::checked(
        endpoint.into(),
        point.into(),
        auth.clone(),
        &["https://push.example.test".into()],
    )
    .unwrap();
    let scope = h.scope(&h.a).await;
    let input = |member, caller_app, app_id, key_version| Registration {
        member,
        caller_app,
        app_id,
        key_version,
        subscription: &subscription,
        locale: "en",
    };
    let mut tx =
        h.db.begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    assert_eq!(
        registry::register(&mut tx, &keys, input(h.a.admin, "other", app, "v1")).await,
        Err(Error::Refused)
    );
    assert_eq!(
        registry::register(&mut tx, &keys, input(h.a.admin, app, app, "wrong")).await,
        Err(Error::Stale)
    );
    assert_eq!(
        registry::register(&mut tx, &keys, input(h.b.admin, app, app, "v1")).await,
        Err(Error::Refused)
    );
    sqlx::query("INSERT INTO notify.push_device(id,tenant_id,user_id,platform,token,environment,app_id,locale) SELECT gen_random_uuid(),$1,$2,'apple',repeat('a',62)||lpad(to_hex(i),2,'0'),'production','ABCDE12345.io.example.app','en' FROM generate_series(1,20) i")
        .bind(h.a.uuid()).bind(h.a.admin).execute(tx.conn()).await.unwrap();
    assert_eq!(
        registry::register(&mut tx, &keys, input(h.a.admin, app, app, "v1")).await,
        Err(Error::Limit)
    );
    sqlx::query("DELETE FROM notify.push_device WHERE tenant_id=$1 AND user_id=$2 AND token=$3")
        .bind(h.a.uuid())
        .bind(h.a.admin)
        .bind(format!("{}01", "a".repeat(62)))
        .execute(tx.conn())
        .await
        .unwrap();
    let first = registry::register(&mut tx, &keys, input(h.a.admin, app, app, "v1"))
        .await
        .unwrap();
    assert!(first.created);
    assert_eq!(registry::list(&mut tx, h.a.admin, app).await.unwrap().len(), 1);
    assert!(registry::list(&mut tx, h.a.admin, "other").await.unwrap().is_empty());
    assert!(registry::list(&mut tx, h.b.admin, app).await.unwrap().is_empty());
    tx.commit().await.unwrap();
    let lines = crate::protection::vault::status_lines(&h.db, &keys, Some(h.a.slug))
        .await
        .unwrap();
    assert_eq!(count(&lines, old), count(&before, old) + 1);
    let other_scope = h.scope(&h.b).await;
    let mut other_tx =
        h.db.begin_tenant(&other_scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    assert_eq!(
        registry::register(&mut other_tx, &keys, input(h.b.admin, app, app, "v1")).await,
        Err(Error::Refused)
    );
    assert!(
        !registry::unregister(&mut other_tx, h.b.admin, app, first.id)
            .await
            .unwrap()
    );
    other_tx.commit().await.unwrap();
    let second_member = h.user(&h.a, "webpush-test-peer@example.test", "Standard User").await;
    let mut tx =
        h.db.begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let second = registry::register(&mut tx, &keys, input(h.a.admin, app, app, "v1"))
        .await
        .unwrap();
    assert_eq!(second.id, first.id);
    assert!(!second.created);
    assert_ne!(second.revision, first.revision);
    let moved = registry::register(&mut tx, &keys, input(second_member, app, app, "v1"))
        .await
        .unwrap();
    assert_eq!(moved.id, second.id);
    assert_ne!(moved.revision, second.revision);
    assert!(registry::list(&mut tx, h.a.admin, app).await.unwrap().is_empty());
    assert_eq!(registry::list(&mut tx, second_member, app).await.unwrap().len(), 1);
    assert!(!registry::unregister(&mut tx, h.a.admin, app, moved.id).await.unwrap());
    let second = registry::register(&mut tx, &keys, input(h.a.admin, app, app, "v1"))
        .await
        .unwrap();
    assert_eq!(second.id, moved.id);
    assert_ne!(second.revision, moved.revision);
    assert!(
        !registry::prune(&mut tx, second_member, app, moved.id, moved.revision)
            .await
            .unwrap()
    );

    assert!(
        !registry::prune(&mut tx, h.a.admin, app, first.id, first.revision)
            .await
            .unwrap()
    );
    assert!(
        !registry::unregister(&mut tx, h.a.admin, "other", second.id)
            .await
            .unwrap()
    );
    assert!(!registry::unregister(&mut tx, h.b.admin, app, second.id).await.unwrap());
    let (token, envelope, kid): (Option<String>, Vec<u8>, Vec<u8>) =
        sqlx::query_as("SELECT token,web_envelope,web_kid FROM notify.push_device WHERE tenant_id=$1 AND id=$2")
            .bind(h.a.uuid())
            .bind(second.id)
            .fetch_one(tx.conn())
            .await
            .unwrap();
    assert!(token.is_none());
    assert_eq!(core_vault::claimed_dek(&envelope), Some(old));
    assert_eq!(kid, old.bytes());
    assert!(
        !envelope
            .windows(endpoint.len())
            .any(|chunk| chunk == endpoint.as_bytes())
    );
    assert!(!envelope.windows(auth.len()).any(|chunk| chunk == auth.as_bytes()));
    tx.commit().await.unwrap();
    let next_key = directory
        .rotate(Owner::Tenant(h.a.uuid()), PURPOSE_VAULT)
        .await
        .unwrap();
    assert_ne!(next_key, old);
    keys.evict(old);
    // Corrupt only the browser envelope tag. The credential will rewrap, but this row must
    // stay under the old DEK and independently prevent key destruction until repaired or revoked.
    let mut tampered = envelope.clone();
    *tampered.last_mut().unwrap() ^= 1;
    let mut admin = h.tdb.admin().await;
    sqlx::query("UPDATE notify.push_device SET web_envelope=$3 WHERE tenant_id=$1 AND id=$2")
        .bind(h.a.uuid())
        .bind(second.id)
        .bind(&tampered)
        .execute(&mut admin)
        .await
        .unwrap();
    let mut out = Vec::new();
    assert_eq!(
        crate::protection::vault::rewrap(&h.db, &keys, Some(h.a.slug), 100, &mut out)
            .await
            .unwrap(),
        1
    );
    let lines = crate::protection::vault::status_lines(&h.db, &keys, Some(h.a.slug))
        .await
        .unwrap();
    assert_eq!(count(&lines, old), 1);
    assert_eq!(
        crate::protection::keys_in_use(&h.db, h.registry.catalog(), &keys, h.a.uuid(), &[old])
            .await
            .unwrap(),
        vec![old]
    );
    sqlx::query("UPDATE notify.push_device SET web_envelope=$3 WHERE tenant_id=$1 AND id=$2")
        .bind(h.a.uuid())
        .bind(second.id)
        .bind(&envelope)
        .execute(&mut admin)
        .await
        .unwrap();
    drop(admin);
    let mut out = Vec::new();
    assert_eq!(
        crate::protection::vault::rewrap(&h.db, &keys, Some(h.a.slug), 100, &mut out)
            .await
            .unwrap(),
        0
    );
    let lines = crate::protection::vault::status_lines(&h.db, &keys, Some(h.a.slug))
        .await
        .unwrap();
    assert_eq!(count(&lines, old), 0);
    assert!(
        crate::protection::keys_in_use(&h.db, h.registry.catalog(), &keys, h.a.uuid(), &[old])
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(count(&lines, next_key), count(&before, old) + 1);
    let mut tx =
        h.db.begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let (version, revision, envelope): (String, Uuid, Vec<u8>) = sqlx::query_as(
        "SELECT web_key_version,web_revision,web_envelope FROM notify.push_device WHERE tenant_id=$1 AND id=$2",
    )
    .bind(h.a.uuid())
    .bind(second.id)
    .fetch_one(tx.conn())
    .await
    .unwrap();
    assert_eq!(version, "v1");
    assert_eq!(revision, second.revision);
    assert_eq!(core_vault::claimed_dek(&envelope), Some(next_key));
    assert!(
        !registry::prune(&mut tx, h.a.admin, app, first.id, first.revision)
            .await
            .unwrap()
    );
    assert!(registry::unregister(&mut tx, h.a.admin, app, second.id).await.unwrap());
    assert!(!registry::unregister(&mut tx, h.a.admin, app, second.id).await.unwrap());
    tx.commit().await.unwrap();
    let lines = crate::protection::vault::status_lines(&h.db, &keys, Some(h.a.slug))
        .await
        .unwrap();
    assert_eq!(count(&lines, next_key), count(&before, old));
}

/// P6.14 signed browser enrollment on the actual migrated identity/notify tables and exact
/// enrollment transaction. The synthetic provider resolver supplies a public fixture address;
/// enrollment performs DNS preflight only, and no HTTP request or live provider is used.
#[sqlx::test(migrations = false)]
async fn signed_web_enrollment_is_one_shot_and_uses_the_live_durable_grant(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    use crate::vault::web_enrollment::{self as enrollment, Authority, Metrics};
    use axum::http::{HeaderMap, HeaderValue};
    use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
    use kn_service::assertion::{self, web_enrollment as proof};
    use std::net::IpAddr;
    const POINT: &str = "BGsX0fLhLEJH-Lzm5WOkQPJ3A32BLeszoPShOUXYmMKWT-NC4v4af5uO5-tKfA-eFivOM1drMV7Oy7ZAaDe_UfU";
    const ORIGIN: &str = "https://push.example.test";
    struct FixtureDns;
    impl kn_egress::Lookup for FixtureDns {
        fn lookup(&self, host: String, port: u16) -> futures::future::BoxFuture<'static, std::io::Result<Vec<IpAddr>>> {
            assert_eq!((host.as_str(), port), ("push.example.test", 443));
            Box::pin(async { Ok(vec!["8.8.8.8".parse().unwrap()]) })
        }
    }
    let h = Harness::new(pool, connect).await;
    kn_db::migrate::run(
        &h.tdb.database(),
        &[
            kn_db::migrate::Migrations::new(
                "identity",
                sqlx::migrate!("../../../kn-identity/crates/kn-identity/migrations"),
            ),
            kn_db::migrate::Migrations::new(
                "notify",
                sqlx::migrate!("../../../kn-notify/crates/kn-notify/migrations"),
            ),
        ],
        &[],
        &kn_db::DbOptions::default(),
    )
    .await
    .unwrap();
    let (status, app) = h.call(Method::POST, &api_path(&h.a,"connected-apps"), &h.a, Some(h.a.admin),
        Some(json!({"data":{"type":"connected-apps","attributes":{"name":"signed-browser-fixture","clientType":"public","grantTypes":["authorization_code"],"scopes":["openid"],"redirectUris":["https://app.example.test/cb"]}}}))).await;
    assert_eq!(status, StatusCode::CREATED, "{app}");
    let app = app["data"]["attributes"]["clientId"].as_str().unwrap();
    let mut private = [0_u8; 32];
    private[31] = 1;
    let (status, key) = h.call(Method::POST, &collection_path(&h.a), &h.a, Some(h.a.admin),
        Some(json!({"data":{"type":"credentials","attributes":{"name":"signed-web-key","credentialType":"web-push-vapid","properties":{"appId":app,"origin":"https://app.example.test","keyVersion":"v1","publicKey":POINT,"contact":"mailto:push@example.test","state":"current"},"secret":{"privateKey":URL_SAFE_NO_PAD.encode(private)}}}}))).await;
    assert_eq!(status, StatusCode::CREATED, "{}", code(&key));
    let key_id = resource_id(&key);
    let key_uuid = crate::testing::parse_any(&key_id).unwrap();
    let scope = h.scope(&h.a).await;
    let mut tx =
        h.db.begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let assignment: Uuid =
        sqlx::query_scalar("SELECT id FROM org_assignment WHERE tenant_id=$1 AND user_id=$2 AND org_node_id=$1")
            .bind(h.a.uuid())
            .bind(h.a.admin)
            .fetch_one(tx.conn())
            .await
            .unwrap();
    let grant = Uuid::now_v7();
    let jti = Uuid::now_v7();
    sqlx::query("INSERT INTO identity.grant(id,tenant_id,user_id,client_id,scope,auth_time,expires_at,updated_at,grant_type,org_assignment_id,org_node_id) VALUES ($1,$2,$3,$4,ARRAY['openid'],clock_timestamp(),clock_timestamp()+interval '10 minutes',clock_timestamp(),'authorization_code',$5,$2)")
        .bind(grant).bind(h.a.uuid()).bind(h.a.admin).bind(app).bind(assignment).execute(tx.conn()).await.unwrap();
    let cexp: i64 = sqlx::query_scalar("INSERT INTO identity.grant_token(id,tenant_id,grant_id,generation,access_jti,access_expires_at) VALUES ($1,$2,$3,0,$4,clock_timestamp()+interval '5 minutes') RETURNING floor(extract(epoch FROM access_expires_at))::bigint")
        .bind(Uuid::now_v7()).bind(h.a.uuid()).bind(grant).bind(jti).fetch_one(tx.conn()).await.unwrap();
    tx.commit().await.unwrap();
    let tenants = TenantRegistry::new(h.db.clone());
    tenants.load().await.unwrap();
    let egress = Arc::new(
        kn_egress::Egress::new(&kn_egress::Roots::webpki())
            .unwrap()
            .with_lookup(FixtureDns),
    );
    let authority = Authority {
        db: h.db.clone(),
        tenants,
        keys: crate::testing::test_field_keys_on(&h.db),
        emitter: h.emitter.clone(),
        token: kn_config::Secret::new(TOKEN.into()),
        assertion_keys: h.running.signer.keys(),
        egress: egress.clone(),
        providers: core_vault::web_push::provider::Providers::reviewed(),
        metrics: Metrics::new(),
    };
    let endpoint = format!("{ORIGIN}/private-capability");
    let body = serde_json::to_vec(&json!({"data":{"type":"push-devices","attributes":{"platform":"web","appId":app,"keyVersion":"v1","locale":"en-US","subscription":{"endpoint":endpoint,"p256dh":POINT,"auth":URL_SAFE_NO_PAD.encode([9_u8;16])}}}})).unwrap();
    let signed = |tenant: Uuid, slug: &str, audience: &str, nonce: [u8; 16], raw: &[u8], expiry: i64| {
        let now = jiff::Timestamp::now().as_second();
        h.running.signer.sign_claims(&json!({"iss":assertion::ISSUER,"aud":audience,"iat":now,"exp":now+30,"tid":tenant,"sub":h.a.admin,"amr":"app","nid":h.a.uuid(),"aid":assignment,"capp":app,"cexp":expiry,"cjti":jti,"htm":"POST","htu":format!("/{slug}/api/notify/push-devices"),"webEnrollment":proof::Proof::bind(nonce,raw)}))
    };
    let headers = |token: String| {
        let mut headers = HeaderMap::new();
        headers.insert(
            "authorization",
            HeaderValue::from_str(&format!("Bearer {TOKEN}")).unwrap(),
        );
        headers.insert("content-type", HeaderValue::from_static("application/vnd.api+json"));
        headers.insert(proof::FORWARDED_HEADER, HeaderValue::from_str(&token).unwrap());
        headers
    };
    let http_headers = headers(signed(h.a.uuid(), h.a.slug, proof::AUDIENCE, [1; 16], &body, cexp));
    // The running service knows the three reviewed push services only: an otherwise valid signed
    // request for another one is refused before any DNS lookup (R12).
    let response = h
        .http
        .post(h.running.url(enrollment::PATH))
        .headers(http_headers.clone())
        .body(body.clone())
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let refusal: Value = serde_json::from_slice(&response.bytes().await.unwrap()).unwrap();
    assert_eq!(code(&refusal), "PUSH_PROVIDER_UNSUPPORTED");
    let invalid = headers(signed(h.a.uuid(), h.a.slug, "kn-core", [2; 16], &body, cexp));
    assert_eq!(
        enrollment::enroll_synthetic(
            &authority,
            "fixture-invalid",
            &invalid,
            &body,
            &[ORIGIN],
            egress.as_ref()
        )
        .await
        .status(),
        StatusCode::UNAUTHORIZED
    );
    let mut duplicate = http_headers.clone();
    duplicate.append(proof::FORWARDED_HEADER, http_headers[proof::FORWARDED_HEADER].clone());
    assert_eq!(
        enrollment::enroll_synthetic(
            &authority,
            "fixture-duplicate",
            &duplicate,
            &body,
            &[ORIGIN],
            egress.as_ref()
        )
        .await
        .status(),
        StatusCode::UNAUTHORIZED
    );
    let foreign = headers(signed(h.b.uuid(), h.a.slug, proof::AUDIENCE, [2; 16], &body, cexp));
    assert_eq!(
        enrollment::enroll_synthetic(
            &authority,
            "fixture-foreign",
            &foreign,
            &body,
            &[ORIGIN],
            egress.as_ref()
        )
        .await
        .status(),
        StatusCode::FORBIDDEN
    );
    let mut mutated = body.clone();
    mutated.push(b' ');
    assert_eq!(
        enrollment::enroll_synthetic(
            &authority,
            "fixture-mutated",
            &http_headers,
            &mutated,
            &[ORIGIN],
            egress.as_ref()
        )
        .await
        .status(),
        StatusCode::UNAUTHORIZED
    );

    // Failure after registry mutation and receipt reservation: the exact same live proof remains
    // usable after rollback, including its nonce and the credential use update.
    let mut failing = authority.clone();
    failing.emitter = Emitter::new(kn_outbox::Outbox::connect(&h.db).await.unwrap(), || None);
    assert_eq!(
        enrollment::enroll_synthetic(
            &failing,
            "fixture-rollback",
            &http_headers,
            &body,
            &[ORIGIN],
            egress.as_ref()
        )
        .await
        .status(),
        StatusCode::SERVICE_UNAVAILABLE
    );
    let mut tx =
        h.db.begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let count: (i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM notify.push_device), (SELECT count(*) FROM notify.web_push_enrollment_receipt)",
    )
    .fetch_one(tx.conn())
    .await
    .unwrap();
    assert_eq!(count, (0, 0));
    tx.commit().await.unwrap();
    let first = enrollment::enroll_synthetic(
        &authority,
        "fixture-created",
        &http_headers,
        &body,
        &[ORIGIN],
        egress.as_ref(),
    )
    .await;
    assert_eq!(first.status(), StatusCode::CREATED);
    let first: enrollment::DeviceReceipt =
        serde_json::from_slice(&axum::body::to_bytes(first.into_body(), 8192).await.unwrap()).unwrap();
    assert!(first.created);
    assert_eq!(
        enrollment::enroll_synthetic(
            &authority,
            "fixture-replay",
            &http_headers,
            &body,
            &[ORIGIN],
            egress.as_ref()
        )
        .await
        .status(),
        StatusCode::CONFLICT
    );
    let changed_nonce_replay = headers(signed(h.a.uuid(), h.a.slug, proof::AUDIENCE, [1; 16], &mutated, cexp));
    assert_eq!(
        enrollment::enroll_synthetic(
            &authority,
            "fixture-replay-new-sig",
            &changed_nonce_replay,
            &mutated,
            &[ORIGIN],
            egress.as_ref()
        )
        .await
        .status(),
        StatusCode::CONFLICT
    );
    let fresh = headers(signed(h.a.uuid(), h.a.slug, proof::AUDIENCE, [3; 16], &body, cexp));
    let second =
        enrollment::enroll_synthetic(&authority, "fixture-renewed", &fresh, &body, &[ORIGIN], egress.as_ref()).await;
    assert_eq!(second.status(), StatusCode::OK);
    let second: enrollment::DeviceReceipt =
        serde_json::from_slice(&axum::body::to_bytes(second.into_body(), 8192).await.unwrap()).unwrap();
    assert_eq!(second.id, first.id);
    assert!(!second.created);
    let mut tx =
        h.db.begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let count: (i64,i64) = sqlx::query_as("SELECT (SELECT count(*) FROM notify.push_device), (SELECT count(*) FROM notify.web_push_enrollment_receipt WHERE device_id IS NOT NULL)").fetch_one(tx.conn()).await.unwrap();
    assert_eq!(count, (1, 2));
    let used: bool = sqlx::query_scalar(
        "SELECT last_used_at IS NOT NULL FROM credential_state WHERE tenant_id=$1 AND credential_id=$2",
    )
    .bind(h.a.uuid())
    .bind(key_uuid)
    .fetch_one(tx.conn())
    .await
    .unwrap();
    assert!(used);
    sqlx::query("UPDATE identity.grant_token SET revoked_at=clock_timestamp(), revoke_reason='assignment-switch' WHERE tenant_id=$1 AND access_jti=$2")
        .bind(h.a.uuid()).bind(jti).execute(tx.conn()).await.unwrap();
    tx.commit().await.unwrap();
    let revoked = headers(signed(h.a.uuid(), h.a.slug, proof::AUDIENCE, [4; 16], &body, cexp));
    assert_eq!(
        enrollment::enroll_synthetic(
            &authority,
            "fixture-revoked",
            &revoked,
            &body,
            &[ORIGIN],
            egress.as_ref()
        )
        .await
        .status(),
        StatusCode::FORBIDDEN
    );
    let rows = audited(&h, &h.a, &key_uuid.to_string(), 4).await;
    let enrollment_events: Vec<_> = rows
        .iter()
        .filter(|(kind, _)| kind == "vault-credential.web-enrolled")
        .collect();
    assert_eq!(enrollment_events.len(), 2, "{rows:?}");
    assert_eq!(enrollment_events[0].1["deviceId"], first.id.to_string());
    assert!(!format!("{rows:?}").contains("private-capability"));
}
