//! The `migrate` step `rich-text-ast` (kn-dev spec ops/ui-portability R31) on a migrated
//! database: a `RICH_TEXT` column stored as `text` by an earlier release becomes its `jsonb`
//! documents, one `TenantTx` per tenant, resumably, with no record event.

use sqlx::{Postgres, QueryBuilder};

use super::*;

const STEP: &str = core_storage::codec_columns::STEP;

fn doc(text: &str) -> Value {
    json!({"type": "doc", "version": 1, "children": [{"type": "paragraph", "children": [{"type": "text", "text": text}]}]})
}

fn table(scope: &TenantScope, collection: &str) -> String {
    format!("\"{}\".\"{collection}\"", scope.data_schema().as_str())
}

/// `notes` with a `RICH_TEXT` `body`, defined in `scope` by its admin `admin`.
async fn define_notes(h: &Harness, scope: &TenantScope, admin: Uuid) {
    let actor = Actor::User {
        tenant_id: scope.id(),
        user_id: admin,
        via: None,
        credential: Default::default(),
    };
    let request = Request::testing(&actor, None, None);
    let attributes = json!({"name": "notes", "idPrefix": crate::testing::test_prefix("notes"), "displayName": "Notes", "fields": [
        {"name": "title", "type": "STRING"},
        {"name": "body", "type": "RICH_TEXT"},
    ]});
    let body = json!({"data": {"type": define::RESOURCE_TYPE, "attributes": attributes}});
    let mut tx =
        h.db.begin_tenant(scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let mut defined = define::define(&h.pipeline, &mut Tx::Tenant(&mut tx), &request, &body)
        .await
        .unwrap();
    let pending = std::mem::take(&mut defined.pending);
    h.commit(tx, pending, true).await;
}

/// Runs `sql` as the admin.
async fn by_hand(h: &Harness, sql: String) {
    let mut admin = h.tdb.admin().await;
    QueryBuilder::<Postgres>::new(sql)
        .build()
        .execute(&mut admin)
        .await
        .unwrap();
}

/// `notes.body` as an earlier release stored it: a `text` column holding HTML, one row per
/// value; the ids, in order.
async fn legacy_rows(h: &Harness, scope: &TenantScope, values: &[&str]) -> Vec<Uuid> {
    let table = table(scope, "notes");
    by_hand(h, format!("ALTER TABLE {table} DROP COLUMN body")).await;
    by_hand(h, format!("ALTER TABLE {table} ADD COLUMN body text")).await;
    let mut admin = h.tdb.admin().await;
    let mut ids = Vec::new();
    for value in values {
        let id = Uuid::now_v7();
        let mut insert = QueryBuilder::<Postgres>::new(format!(
            "INSERT INTO {table} (id, tenant_id, org_node_id, updated_at, title, body) VALUES ("
        ));
        insert.push_bind(id);
        insert.push(", ");
        insert.push_bind(scope.id().as_uuid());
        insert.push(", ");
        insert.push_bind(scope.id().as_uuid());
        insert.push(", now(), 'n', ");
        insert.push_bind(*value);
        insert.push(")");
        insert.build().execute(&mut admin).await.unwrap();
        ids.push(id);
    }
    ids
}

async fn column_type(h: &Harness, scope: &TenantScope) -> String {
    let mut admin = h.tdb.admin().await;
    sqlx::query_scalar(
        "SELECT format_type(a.atttypid, a.atttypmod) FROM pg_attribute a \
         JOIN pg_class c ON c.oid = a.attrelid JOIN pg_namespace n ON n.oid = c.relnamespace \
         WHERE n.nspname = $1 AND c.relname = 'notes' AND a.attname = 'body' AND NOT a.attisdropped",
    )
    .bind(scope.data_schema().as_str())
    .fetch_one(&mut admin)
    .await
    .unwrap()
}

async fn stored(h: &Harness, scope: &TenantScope, id: Uuid) -> Value {
    let mut admin = h.tdb.admin().await;
    let mut query =
        QueryBuilder::<Postgres>::new(format!("SELECT body::text FROM {} WHERE id = ", table(scope, "notes")));
    query.push_bind(id);
    let text: Option<String> = query.build_query_scalar().fetch_one(&mut admin).await.unwrap();
    text.map_or(Value::Null, |text| serde_json::from_str(&text).unwrap())
}

async fn outbox_rows(h: &Harness) -> i64 {
    let mut admin = h.tdb.admin().await;
    sqlx::query_scalar("SELECT count(*) FROM outbox")
        .fetch_one(&mut admin)
        .await
        .unwrap()
}

/// Runs the step; its report lines, or its failure.
async fn run_step(h: &Harness) -> (Vec<Value>, Result<(), String>) {
    let lines = Arc::new(Mutex::new(Vec::<String>::new()));
    let sink = lines.clone();
    let step =
        crate::collections::codec_columns_step(Arc::new(move |line: &str| sink.lock().unwrap().push(line.to_owned())));
    assert_eq!(step.name(), STEP);
    let sets = [crate::schema::migrations()];
    let result = kn_db::migrate::run(&h.tdb.database(), &sets, &[step], &DbOptions::default())
        .await
        .map(drop)
        .map_err(|e| e.lines().join("\n"));
    let lines = lines
        .lock()
        .unwrap()
        .iter()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    (lines, result)
}

fn converted(lines: &[Value], tenant: &TenantScope) -> bool {
    lines
        .iter()
        .any(|l| l["kind"] == "item" && l["action"] == "UPDATE" && l["tenant"] == tenant.id().to_string())
}

/// R31: each tenant's legacy column becomes `jsonb` documents in that tenant's transaction; a
/// legacy value reads as its document before the step (release N) and after; a value already a
/// document's JSON stays that document, and a null stays null.
#[sqlx::test(migrations = false)]
async fn converts_each_tenant_in_its_tx(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (other, other_admin) = h.other_tenant("tenant-b").await;
    define_notes(&h, &h.scope, h.admin).await;
    define_notes(&h, &other, other_admin).await;
    let as_json = doc("kept").to_string();
    let ids = legacy_rows(&h, &h.scope, &["<p>Hello <b>you</b><script>x()</script></p>", &as_json]).await;
    let other_ids = legacy_rows(&h, &other, &["plain"]).await;
    let mut admin = h.tdb.admin().await;
    let mut insert = QueryBuilder::<Postgres>::new(format!(
        "INSERT INTO {} (id, tenant_id, org_node_id, updated_at, title) VALUES (",
        table(&h.scope, "notes")
    ));
    insert.push_bind(Uuid::now_v7());
    insert.push(", ");
    insert.push_bind(h.scope.id().as_uuid());
    insert.push(", ");
    insert.push_bind(h.scope.id().as_uuid());
    insert.push(", now(), 'empty')");
    insert.build().execute(&mut admin).await.unwrap();

    let hello = json!({"type": "doc", "version": 1, "children": [{"type": "paragraph", "children": [
        {"type": "text", "text": "Hello "}, {"type": "text", "text": "you", "marks": ["bold"]}
    ]}]});
    let (status, before) = h.call(Method::GET, &format!("notes/{}", ids[0]), None).await;
    assert_eq!(status, StatusCode::OK, "{before}");
    assert_eq!(
        before["data"]["attributes"]["body"], hello,
        "a legacy value reads as its document"
    );

    let (lines, result) = run_step(&h).await;
    result.unwrap();
    assert!(converted(&lines, &h.scope) && converted(&lines, &other), "{lines:?}");
    for line in &lines {
        let text = line.to_string();
        assert!(
            !text.contains("Hello") && !text.contains("plain"),
            "only counts are reported: {text}"
        );
    }
    assert_eq!(column_type(&h, &h.scope).await, "jsonb");
    assert_eq!(column_type(&h, &other).await, "jsonb");
    assert_eq!(stored(&h, &h.scope, ids[0]).await, hello);
    assert_eq!(stored(&h, &h.scope, ids[1]).await, doc("kept"));
    assert_eq!(stored(&h, &other, other_ids[0]).await, doc("plain"));
    let (status, after) = h.call(Method::GET, &format!("notes/{}", ids[0]), None).await;
    assert_eq!(status, StatusCode::OK, "{after}");
    assert_eq!(after["data"]["attributes"]["body"], hello);
    let (_, list) = h.call(Method::GET, "notes?filter[title][eq]=empty", None).await;
    assert_eq!(list["data"][0]["attributes"]["body"], Value::Null, "{list}");
}

/// R31: a tenant that fails rolls back alone and the step fails; a rerun converts what is left
/// and leaves a converted tenant as it is.
#[sqlx::test(migrations = false)]
async fn resumes_after_a_crash(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (other, other_admin) = h.other_tenant("tenant-b").await;
    define_notes(&h, &h.scope, h.admin).await;
    define_notes(&h, &other, other_admin).await;
    let ids = legacy_rows(&h, &h.scope, &["<p>a</p>"]).await;
    let other_ids = legacy_rows(&h, &other, &["<p>b</p>"]).await;
    // The other tenant's conversion cannot start: its building column is taken.
    by_hand(
        &h,
        format!(
            "ALTER TABLE {} ADD COLUMN kn_codec_building jsonb",
            table(&other, "notes")
        ),
    )
    .await;

    let (lines, result) = run_step(&h).await;
    assert!(result.is_err(), "{lines:?}");
    assert!(converted(&lines, &h.scope), "{lines:?}");
    assert_eq!(column_type(&h, &h.scope).await, "jsonb");
    assert_eq!(column_type(&h, &other).await, "text", "the failed tenant rolled back");

    by_hand(
        &h,
        format!("ALTER TABLE {} DROP COLUMN kn_codec_building", table(&other, "notes")),
    )
    .await;
    let (lines, result) = run_step(&h).await;
    result.unwrap();
    assert!(converted(&lines, &other) && !converted(&lines, &h.scope), "{lines:?}");
    assert_eq!(stored(&h, &h.scope, ids[0]).await, doc("a"));
    assert_eq!(stored(&h, &other, other_ids[0]).await, doc("b"));

    let (lines, result) = run_step(&h).await;
    result.unwrap();
    assert!(
        !converted(&lines, &h.scope) && !converted(&lines, &other),
        "a third run converts nothing"
    );
}

/// R31: the step writes no outbox row (no record event) and no history.
#[sqlx::test(migrations = false)]
async fn emits_no_record_events(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    define_notes(&h, &h.scope, h.admin).await;
    legacy_rows(&h, &h.scope, &["<p>a</p>", "<p>b</p>"]).await;
    let before = outbox_rows(&h).await;
    let (lines, result) = run_step(&h).await;
    result.unwrap();
    assert!(converted(&lines, &h.scope), "{lines:?}");
    assert_eq!(outbox_rows(&h).await, before);
}

/// R27: an HTML string written through the record API is imported by the codec before the type
/// check, on create and update, and served as its document (the pipeline's stage 6 coerces
/// with the field's codec, not the storage type alone).
#[sqlx::test(migrations = false)]
async fn an_html_string_is_imported_on_write(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    define_notes(&h, &h.scope, h.admin).await;
    let created = h.create("notes", json!({"title": "n", "body": "<p>a</p>"})).await;
    assert_eq!(created["attributes"]["body"], doc("a"), "{created}");
    let id = created["id"].as_str().unwrap().to_owned();
    let patch = json!({"data": {"type": "notes", "id": id, "attributes": {"body": "<p>b</p>"}}});
    let (status, body) = h.call(Method::PATCH, &format!("notes/{id}"), Some(patch)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["attributes"]["body"], doc("b"));
    assert_eq!(stored(&h, &h.scope, id.parse().unwrap()).await, doc("b"));
}
