#![allow(clippy::unwrap_used)]

use std::sync::Mutex;

use kn_db::DbOptions;
use kn_db::migrate::run as migrate_run;
use sqlx::postgres::{PgConnectOptions, PgConnection, PgPoolOptions};

use super::*;
use crate::testing::migrated;

/// Each row of the spec's table (§3, R20): an old inline and the new one.
fn table() -> Vec<(Value, Value)> {
    let inline = |more: Value| {
        let mut node = json!({"type": "field", "path": "x"});
        node.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        node
    };
    [
        (
            json!({"format": {"style": "decimal", "minFractionDigits": 2, "maxFractionDigits": 4, "grouping": false}}),
            json!({"format": {"kind": "number", "minDigits": 2, "digits": 4, "grouping": false}}),
        ),
        (
            json!({"format": {"style": "decimal"}}),
            json!({"format": {"kind": "number", "digits": 6}}),
        ),
        (
            json!({"format": {"style": "decimal", "minFractionDigits": 8}}),
            json!({"format": {"kind": "number", "minDigits": 8, "digits": 8}}),
        ),
        (
            json!({"format": {"style": "percent", "maxFractionDigits": 1}}),
            json!({"format": {"kind": "percent", "scale": "points", "digits": 1}}),
        ),
        (
            json!({"format": {"style": "percent"}}),
            json!({"format": {"kind": "percent", "scale": "points", "digits": 6}}),
        ),
        (
            json!({"format": {"style": "currency", "display": "name", "currency": "EUR"}}),
            json!({"format": {"kind": "currency", "currencyDisplay": "name", "currency": "EUR"}}),
        ),
        (
            json!({"format": {"style": "currency"}}),
            json!({"format": {"kind": "currency"}}),
        ),
        (
            json!({"format": {"style": "date", "length": "long"}}),
            json!({"format": {"kind": "date", "dateForm": "long"}}),
        ),
        (
            json!({"format": {"style": "datetime", "length": "short"}}),
            json!({"format": {"kind": "datetime", "dateForm": "short", "time": true}}),
        ),
        (
            json!({"format": {"style": "datetime"}}),
            json!({"format": {"kind": "datetime", "time": true}}),
        ),
        (
            json!({"format": {"style": "time", "length": "full"}}),
            json!({"format": {"kind": "datetime", "dateForm": "time"}}),
        ),
        (
            json!({"format": {"style": "boolean", "true": "Yes", "false": "No"}}),
            json!({"labels": {"true": "Yes", "false": "No"}}),
        ),
    ]
    .map(|(old, new)| (inline(old), inline(new)))
    .into()
}

/// R20: each row of the table becomes a valid `value-format.v1`, wherever it stands; a new format,
/// and a member that is no format, stay.
#[test]
fn every_old_format_has_its_new_form() {
    for (old, new) in table() {
        let mut nested =
            json!([{"type": "columns", "style": {"tone": "muted"}, "columns": [{"blocks": [old.clone()]}]}]);
        assert!(rewrite(&mut nested), "{old}");
        assert_eq!(nested[0]["columns"][0]["blocks"][0], new, "{old}");
        assert!(!rewrite(&mut nested), "{old}: rewritten twice");
        if let Some(format) = new.get("format") {
            assert!(core_metadata::value_format::problems(format).is_empty(), "{format}");
        }
    }
    let mut kept = json!([{"format": {"kind": "number"}}, {"style": {"style": "decimal"}}, {"format": "text"}]);
    assert!(!rewrite(&mut kept));
}

async fn migrate_step(tdb: &kn_db::testing::TestDatabase) -> Vec<String> {
    let lines = Arc::new(Mutex::new(Vec::new()));
    let sink = lines.clone();
    let step = step(Arc::new(move |line: &str| sink.lock().unwrap().push(line.to_owned())));
    if let Err(e) = migrate_run(
        &tdb.database(),
        &[crate::schema::migrations()],
        &[step],
        &DbOptions::default(),
    )
    .await
    {
        panic!("migrate: {}", e.lines().join("\n"));
    }
    std::mem::take(&mut *lines.lock().unwrap())
}

async fn tenant_row(admin: &mut PgConnection, slug: &str) -> Uuid {
    let id = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO tenant (id, slug, data_schema, name, edition, status, updated_at) VALUES \
         ($1, $2, $3, $2, 'PROFESSIONAL', 'ACTIVE', now())",
    )
    .bind(id)
    .bind(slug)
    .bind(format!("t_{}", slug.replace('-', "_")))
    .execute(admin)
    .await
    .unwrap();
    id
}

async fn document(admin: &mut PgConnection, tenant: Uuid, key: &str, body: &Value) -> Uuid {
    let id = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO document_template (id, tenant_id, key, label, collection, file_name, body) \
         VALUES ($1, $2, $3, 'A letter', 'orders', $4, $5)",
    )
    .bind(id)
    .bind(tenant)
    .bind(key)
    .bind(json!([{"type": "field", "path": "paid", "format": {"style": "boolean", "true": "Yes", "false": "No"}}]))
    .bind(body)
    .execute(admin)
    .await
    .unwrap();
    id
}

/// A form signed on `revision`: its document, its answers and its evidence.
async fn signed_form(admin: &mut PgConnection, tenant: Uuid, template: Uuid, revision: Uuid) {
    let (document, form) = (Uuid::now_v7(), Uuid::now_v7());
    sqlx::query(
        "INSERT INTO document (id, tenant_id, org_node_id, name, template, template_version, collection, record, \
         locale, time_zone, page_count, byte_size, sha256, viewer_pages, generated_by, generated_via, stored_bytes) \
         VALUES ($1, $2, $2, 'election.pdf', 'election', 1, 'people', $2, 'en', 'UTC', 1, 1, repeat('a', 64), 0, $2, \
         'api', 1)",
    )
    .bind(document)
    .bind(tenant)
    .execute(&mut *admin)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO form_document (id, tenant_id, org_node_id, revision_id, template_id, template, template_version, \
         label, collection, record, signer, status, answers, started_by, started_via, signed_at, document_id) \
         VALUES ($1, $2, $2, $3, $4, 'election', 1, 'Election', 'people', $2, $2, 'signed', $5, $2, 'api', now(), $6)",
    )
    .bind(form)
    .bind(tenant)
    .bind(revision)
    .bind(template)
    .bind(vec![7u8; 64])
    .bind(document)
    .execute(&mut *admin)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO form_evidence (id, tenant_id, form_document_id, review_id, challenge_hash, signer, method, \
         content_digest, signed_at, evidence) VALUES ($1, $2, $3, $1, $4, $2, 'typed', repeat('b', 64), now(), $5)",
    )
    .bind(Uuid::now_v7())
    .bind(tenant)
    .bind(form)
    .bind(vec![1u8; 32])
    .bind(vec![9u8; 64])
    .execute(admin)
    .await
    .unwrap();
}

/// Every signed form with its file's digest and its evidence, whole.
async fn signed_rows(admin: &mut PgConnection) -> Value {
    sqlx::query_scalar(
        "SELECT jsonb_agg(jsonb_build_array(to_jsonb(d), to_jsonb(f), to_jsonb(e))) FROM form_document f \
         JOIN document d ON d.id = f.document_id JOIN form_evidence e ON e.form_document_id = f.id",
    )
    .fetch_one(admin)
    .await
    .unwrap()
}

async fn hash_of(db: &Db, tenant: Uuid, id: Uuid) -> String {
    let registry = crate::wiring::registry().unwrap();
    let collection = registry.get(DOCUMENTS).unwrap();
    let tenant = kn_db::TenantId::from_uuid(tenant).unwrap();
    let mut tx = db.begin_platform("test: read a template").await.unwrap();
    let row = store::find(&mut Tx::PlatformFor(&mut tx, tenant), collection, id, false)
        .await
        .unwrap()
        .unwrap();
    content_hash(collection, &row)
}

/// R20: every stored format of live documents, forms and started forms' definitions, in every
/// tenant, a template that would not pass its save check included. A packaged row nobody edited
/// keeps reading as unedited, an edited one as edited, and a signed form stays byte for byte. Rerun, it writes nothing.
#[sqlx::test(migrations = false)]
async fn document_value_formats(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = migrated(pool, connect).await;
    let db = tdb.db();
    let mut admin = tdb.admin().await;
    let (a, b) = (
        tenant_row(&mut admin, "tenant-a").await,
        tenant_row(&mut admin, "tenant-b").await,
    );
    let (old, new): (Vec<Value>, Vec<Value>) = table().into_iter().unzip();
    let body = json!([{"type": "paragraph", "content": old}]);
    let packaged = document(&mut admin, a, "packaged", &body).await;
    let edited = document(&mut admin, a, "edited", &body).await;
    let plain = document(&mut admin, a, "plain", &json!([])).await;
    sqlx::query("UPDATE document_template SET file_name = NULL WHERE id = $1")
        .bind(plain)
        .execute(&mut admin)
        .await
        .unwrap();
    // No collection of this name, no such block: nobody could save it, and it is rewritten too.
    let invalid = json!([{"type": "gone", "content": [{"format": {"style": "decimal"}}]}]);
    let invalid = document(&mut admin, b, "invalid", &invalid).await;
    for (id, hash) in [
        (packaged, hash_of(&db, a, packaged).await),
        (edited, "another".to_owned()),
    ] {
        sqlx::query(
            "INSERT INTO package_resource (id, tenant_id, package_key, resource_type, natural_key, resource_id, \
             ownership, content_hash, package_version, updated_at) \
             VALUES ($1, $2, 'core', $3, $4, $5, 'CREATED', $6, '1', now())",
        )
        .bind(Uuid::now_v7())
        .bind(a)
        .bind(DOCUMENTS)
        .bind(id.to_string())
        .bind(id)
        .bind(hash)
        .execute(&mut admin)
        .await
        .unwrap();
    }
    let fields = json!([{"name": "total", "format": {"style": "currency"}}, {"name": "note"}]);
    let form = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO form_template (id, tenant_id, key, label, collection, source, signer, fields, signature) \
         VALUES ($1, $2, 'election', 'Election', 'people', 'YQ==', 'user', $3, '{}')",
    )
    .bind(form)
    .bind(a)
    .bind(&fields)
    .execute(&mut admin)
    .await
    .unwrap();
    // A constant a write stores is the template's own data, whatever it looks like.
    let writes = json!([{"collection": "elections", "set": {"shape": {"value": {"format": {"style": "decimal"}}}}}]);
    let revision = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO form_template_revision (id, tenant_id, template_id, template, version, definition, source, \
         source_sha256, blank, pages) VALUES ($1, $2, $3, 'election', 1, $4, 'a', repeat('0', 64), 'blank', '[]')",
    )
    .bind(revision)
    .bind(a)
    .bind(form)
    .bind(json!({"fields": fields, "writes": writes}))
    .execute(&mut admin)
    .await
    .unwrap();
    signed_form(&mut admin, a, form, revision).await;
    let signed = signed_rows(&mut admin).await;
    assert_eq!(signed.as_array().map(Vec::len), Some(1));
    let versions = "SELECT count(*) FROM record_version";
    let before: i64 = sqlx::query_scalar(versions).fetch_one(&mut admin).await.unwrap();

    let lines = migrate_step(&tdb).await;
    let ids: std::collections::BTreeSet<String> = lines
        .iter()
        .map(|line| {
            serde_json::from_str::<Value>(line).unwrap()["id"]
                .as_str()
                .unwrap()
                .to_owned()
        })
        .collect();
    assert_eq!(
        ids,
        [packaged, edited, invalid, form, revision]
            .map(|id| id.to_string())
            .into()
    );

    let read = "SELECT file_name, body FROM document_template WHERE id = $1";
    for id in [packaged, edited] {
        let (name, body): (Value, Value) = sqlx::query_as(read).bind(id).fetch_one(&mut admin).await.unwrap();
        assert_eq!(body, json!([{"type": "paragraph", "content": new}]));
        assert_eq!(
            name,
            json!([{"type": "field", "path": "paid", "labels": {"true": "Yes", "false": "No"}}])
        );
    }
    let (_, body): (Value, Value) = sqlx::query_as(read).bind(invalid).fetch_one(&mut admin).await.unwrap();
    assert_eq!(body[0]["content"][0]["format"], json!({"kind": "number", "digits": 6}));
    let wanted = json!([{"name": "total", "format": {"kind": "currency"}}, {"name": "note"}]);
    let fields: Value = sqlx::query_scalar("SELECT fields FROM form_template WHERE id = $1")
        .bind(form)
        .fetch_one(&mut admin)
        .await
        .unwrap();
    assert_eq!(fields, wanted);
    let definition: Value = sqlx::query_scalar("SELECT definition FROM form_template_revision WHERE id = $1")
        .bind(revision)
        .fetch_one(&mut admin)
        .await
        .unwrap();
    assert_eq!(definition, json!({"fields": wanted, "writes": writes}));

    // What somebody signed, its digest and its file are as they were.
    assert_eq!(signed_rows(&mut admin).await, signed);

    // The packaged row still reads as the package's own; the edited one still as edited.
    let hash = "SELECT content_hash FROM package_resource WHERE resource_id = $1";
    let stored: String = sqlx::query_scalar(hash)
        .bind(packaged)
        .fetch_one(&mut admin)
        .await
        .unwrap();
    assert_eq!(stored, hash_of(&db, a, packaged).await);
    let stored: String = sqlx::query_scalar(hash)
        .bind(edited)
        .fetch_one(&mut admin)
        .await
        .unwrap();
    assert_eq!(stored, "another");
    let after: i64 = sqlx::query_scalar(versions).fetch_one(&mut admin).await.unwrap();
    assert_eq!(after, before);
    let events: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM outbox WHERE convert_from(payload, 'UTF8') ~ '\"(document|form)-templates\"'",
    )
    .fetch_one(&mut admin)
    .await
    .unwrap();
    assert_eq!(events, 4);

    // Rerun, it writes nothing.
    assert_eq!(migrate_step(&tdb).await, Vec::<String>::new());
}
