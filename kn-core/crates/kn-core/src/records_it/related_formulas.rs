//! Kn-dev spec p8/40 §2 H: formulas that read through a relationship, over the real hooks, the
//! real record routes and Postgres.

use super::*;
use core_model::VALIDATION_RULES;
use std::sync::OnceLock;
use tracing_subscriber::layer::SubscriberExt as _;

/// The collection of every related read of this process (nextest runs one test per process).
static READS: OnceLock<Mutex<Vec<String>>> = OnceLock::new();

struct Counter;

impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for Counter {
    fn on_event(&self, event: &tracing::Event<'_>, _: tracing_subscriber::layer::Context<'_, S>) {
        struct Name(Option<String>);
        impl tracing::field::Visit for Name {
            fn record_debug(&mut self, _: &tracing::field::Field, _: &dyn std::fmt::Debug) {}
            fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
                if field.name() == "collection" {
                    self.0 = Some(value.to_owned());
                }
            }
        }
        if event.metadata().target() == "kn_core::related" {
            let mut name = Name(None);
            event.record(&mut name);
            READS.get().unwrap().lock().unwrap().extend(name.0);
        }
    }
}

/// Counts the related reads from here on.
fn count_reads() {
    READS.get_or_init(Mutex::default);
    tracing::subscriber::set_global_default(tracing_subscriber::registry().with(Counter)).unwrap();
}

/// The related reads since the last call.
fn reads() -> Vec<String> {
    std::mem::take(&mut *READS.get().unwrap().lock().unwrap())
}

fn formula(name: &str, expression: &str) -> Value {
    json!({"name": name, "type": "FORMULA", "formula": {"expression": expression, "returnType": "TEXT"}})
}

/// `accounts` with an owner, and `deals` that read them: `region` one relationship away, `owner`
/// two. The id of `deals`.
async fn setup(h: &Harness) -> Uuid {
    h.define(
        "accounts",
        Some("name"),
        json!([
            {"name": "name", "type": "STRING", "required": true},
            {"name": "region", "type": "STRING"},
            {"name": "owner", "type": "LOOKUP", "reference": {"collection": "users"}},
        ]),
        true,
    )
    .await;
    h.define(
        "deals",
        Some("name"),
        json!([
            {"name": "name", "type": "STRING", "required": true},
            {"name": "account", "type": "LOOKUP", "reference": {"collection": "accounts"}},
            formula("region", "account.region"),
            formula("owner", "account.owner.email"),
            formula("unused", "IF(true, 'x', account.region)"),
        ]),
        true,
    )
    .await
}

async fn account(h: &Harness, name: &str, region: &str) -> String {
    let admin = h.admin.to_string();
    id(&h
        .create_document(
            "accounts",
            linked(
                json!({"name": name, "region": region}),
                &[("owner", "users", Some(admin.as_str()))],
            ),
        )
        .await)
}

fn deal(name: &str, account: Option<&str>) -> Value {
    linked(json!({"name": name}), &[("account", "accounts", account)])
}

/// Each listed deal's attribute `field`, by name.
async fn listed(h: &Harness, query: &str, field: &str) -> Vec<Value> {
    let (status, body) = h.call(Method::GET, &format!("deals?sort=name{query}"), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|deal| deal["attributes"][field].clone())
        .collect()
}

/// R45: a page of records sends one statement per relationship path, however many records and
/// formula fields read through it; R47: an empty reference is null, without an error.
#[sqlx::test(migrations = false)]
async fn one_statement_per_path(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    setup(&h).await;
    let north = account(&h, "Acme", "North").await;
    let south = account(&h, "Globex", "South").await;
    for (name, account) in [
        ("a", Some(&north)),
        ("b", Some(&south)),
        ("c", Some(&north)),
        ("d", None),
    ] {
        h.create_document("deals", deal(name, account.map(String::as_str)))
            .await;
    }
    count_reads();
    assert_eq!(
        listed(&h, "", "region").await,
        [json!("North"), json!("South"), json!("North"), Value::Null]
    );
    assert_eq!(reads(), ["accounts", "users"]);
    let owners = listed(&h, "", "owner").await;
    assert!(owners[0].is_string() && owners[0] == owners[1], "{owners:?}");
    assert_eq!(owners[3], Value::Null);
    let (_, body) = h.call(Method::GET, "deals?sort=-name&page[size]=1", None).await;
    assert_eq!(body["data"][0]["attributes"]["name"], "d");
    assert!(body["data"][0]["meta"].get("formulaErrors").is_none(), "{body}");
    h.stop().await;
}

/// R45: only a formula field the response serves is read for.
#[sqlx::test(migrations = false)]
async fn only_served_fields(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    setup(&h).await;
    let north = account(&h, "Acme", "North").await;
    h.create_document("deals", deal("a", Some(&north))).await;
    count_reads();
    listed(&h, "&fields[deals]=name", "name").await;
    assert_eq!(reads(), Vec::<String>::new());
    assert_eq!(listed(&h, "&fields[deals]=region", "region").await, [json!("North")]);
    assert_eq!(reads(), ["accounts"]);
    h.stop().await;
}

/// R45: a row the response includes is not read again.
#[sqlx::test(migrations = false)]
async fn included_rows_reused(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    setup(&h).await;
    let north = account(&h, "Acme", "North").await;
    let created = h.create_document("deals", deal("a", Some(&north))).await;
    count_reads();
    assert_eq!(listed(&h, "&include=account", "region").await, [json!("North")]);
    assert_eq!(reads(), ["users"]);
    let (status, body) = h
        .call(
            Method::GET,
            &format!("deals/{}?include=account.owner", id(&created)),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["attributes"]["region"], "North");
    assert_eq!(reads(), Vec::<String>::new());
    h.stop().await;
}

/// R47: a target the caller cannot read and one that is gone answer alike, an unused branch
/// included, and the request succeeds.
#[sqlx::test(migrations = false)]
async fn an_unreadable_target_is_an_error_of_the_formula(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    setup(&h).await;
    let north = account(&h, "Acme", "North").await;
    h.create_document("deals", deal("a", Some(&north))).await;
    h.rules.lock().unwrap().deny_read.insert("accounts".to_owned());
    let (status, body) = h.call(Method::GET, "deals", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    for field in ["region", "owner", "unused"] {
        assert_eq!(body["data"][0]["attributes"][field], Value::Null, "{field}: {body}");
        assert_eq!(
            body["data"][0]["meta"]["formulaErrors"][field]["code"], "RELATED_NOT_READABLE",
            "{field}: {body}"
        );
    }
    h.stop().await;
}

/// The refusal of a new field `definition` on collection `owner`, as its first diagnostic.
async fn refusal(h: &Harness, owner: Uuid, definition: Value) -> Option<String> {
    let actor = h.actor();
    let request = Request::testing(&actor, None, None);
    let fields = h.pipeline.registry().get(FIELDS).unwrap();
    let mut body = json!({"collectionId": owner.to_string(), "fieldType": "FORMULA"});
    body.as_object_mut()
        .unwrap()
        .extend(definition.as_object().unwrap().clone());
    let mut tx =
        h.db.begin_tenant(&h.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let written = h
        .pipeline
        .create(&mut Tx::Tenant(&mut tx), &request, fields, record(body))
        .await;
    tx.rollback().await.unwrap();
    written.err().map(|error| format!("{error:?}"))
}

fn draft(expression: &str) -> Value {
    json!({"name": "more", "formula": {"expression": expression, "returnType": "TEXT"}})
}

/// R44: the depth and the paths of a collection are settings, judged at save; a stored formula
/// past a lowered setting still answers.
#[sqlx::test(migrations = false)]
async fn limits(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::with(
        pool,
        connect,
        &[("formulas.related.max-depth", "2"), ("formulas.related.max-paths", "2")],
    )
    .await;
    let deals = setup(&h).await;
    assert_eq!(refusal(&h, deals, draft("account.name")).await, None);
    let deep = refusal(&h, deals, draft("account.owner.managerId.email"))
        .await
        .unwrap();
    assert!(deep.contains("RELATED_LIMIT"), "{deep}");
    let wide = refusal(&h, deals, draft("createdBy.email")).await.unwrap();
    assert!(wide.contains("RELATED_LIMIT"), "{wide}");
    h.stop().await;
}

/// R45: past `formulas.related.timeout-ms` the formula is null with its error, not the request's.
#[sqlx::test(migrations = false)]
async fn timeout(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::with(pool, connect, &[("formulas.related.timeout-ms", "50")]).await;
    setup(&h).await;
    let north = account(&h, "Acme", "North").await;
    h.create_document("deals", deal("a", Some(&north))).await;
    h.rules
        .lock()
        .unwrap()
        .delay_on
        .insert("accounts".to_owned(), Duration::from_millis(200));
    let (status, body) = h.call(Method::GET, "deals", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"][0]["attributes"]["region"], Value::Null);
    assert_eq!(
        body["data"][0]["meta"]["formulaErrors"]["region"]["code"], "RELATED_TIMEOUT",
        "{body}"
    );
    h.stop().await;
}

/// R48: a rule judges the reference the record will hold; a row the writer may not read refuses
/// the write without judging it.
#[sqlx::test(migrations = false)]
async fn a_rule_judges_the_new_reference(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let deals = setup(&h).await;
    h.system_create(
        VALIDATION_RULES,
        json!({
            "collectionId": deals.to_string(),
            "name": "no_south",
            "errorConditionFormula": "account.region = 'South'",
            "errorMessage": "Not in the south",
        }),
    )
    .await;
    let north = account(&h, "Acme", "North").await;
    let south = account(&h, "Globex", "South").await;
    let created = h.create_document("deals", deal("a", Some(&north))).await;
    let path = format!("deals/{}", id(&created));
    let mut change = deal("a", Some(&south));
    change["data"]["id"] = json!(id(&created));
    let (status, body) = h.call(Method::PATCH, &path, Some(change)).await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::UNPROCESSABLE_ENTITY, "VALIDATION_RULE_FAILED"),
        "{body}"
    );
    h.rules.lock().unwrap().deny_read.insert("accounts".to_owned());
    let (status, body) = h.call(Method::POST, "deals", Some(deal("b", Some(&north)))).await;
    assert_eq!((status, code(&body)), (StatusCode::FORBIDDEN, "FORBIDDEN"), "{body}");
    assert_eq!(body["errors"][0]["meta"]["reason"], "ruleSourceHidden", "{body}");
    h.stop().await;
}

/// R51: a field a path reads is not deleted; R42: a formula field a condition reads does not
/// start to read a path, and the refusal names the reader.
#[sqlx::test(migrations = false)]
async fn adding_a_path_names_the_reader(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    setup(&h).await;
    h.define(
        "visits",
        Some("name"),
        json!([
            {"name": "name", "type": "STRING", "required": true},
            {"name": "account", "type": "LOOKUP", "reference": {"collection": "accounts"}},
            formula("area", "name"),
            {"name": "note", "type": "STRING", "applicableWhen": "area = 'North'"},
        ]),
        true,
    )
    .await;
    let write = async |collection: &str, field: &str, change: Option<Value>| {
        let mut tx =
            h.db.begin_tenant(&h.scope, kn_db::NodeBinding::root("test"))
                .await
                .unwrap();
        let resolved = h
            .engine
            .resolve(&mut tx, collection, core_query::Fresh::Database { lock: false })
            .await
            .unwrap();
        let id = resolved.collection.field(field).unwrap().id.unwrap();
        let actor = h.actor();
        let request = Request::testing(&actor, None, None);
        let fields = h.pipeline.registry().get(FIELDS).unwrap();
        let mut on = Tx::Tenant(&mut tx);
        let result = match change {
            Some(change) => h.pipeline.update(&mut on, &request, fields, id, record(change)).await,
            None => h.pipeline.delete(&mut on, &request, fields, id, true).await,
        };
        tx.rollback().await.unwrap();
        result.map(|_| ()).map_err(|error| format!("{error:?}"))
    };
    let refused = write(
        "visits",
        "area",
        Some(json!({"formula": {"expression": "account.region", "returnType": "TEXT"}})),
    )
    .await
    .unwrap_err();
    assert!(
        refused.contains("RELATED_UNAVAILABLE") && refused.contains("visits.note"),
        "{refused}"
    );
    for (collection, field) in [("accounts", "region"), ("accounts", "owner"), ("deals", "account")] {
        let refused = write(collection, field, None).await.unwrap_err();
        assert!(refused.contains("IN_USE"), "{collection}.{field}: {refused}");
    }
    let renamed = write("accounts", "region", Some(json!({"name": "area"})))
        .await
        .unwrap_err();
    assert!(renamed.contains("IN_USE") || renamed.contains("immutable"), "{renamed}");
    write("accounts", "name", Some(json!({"displayName": "Company"})))
        .await
        .unwrap();
    h.stop().await;
}
