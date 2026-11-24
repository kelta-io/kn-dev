//! Kn-dev spec p6/12 → Routes, Generate steps 1–5 and 8, C24, C26–C28 through the real router.
//! A stored document is inserted as step 9 would leave it, so the reads, the list and the delete
//! run without a render; the test service never warms the renderer, so a generation past its
//! checks answers `503 DOCUMENT_RENDER_BUSY` (build notes B2). The render itself is the
//! acceptance suite's (`acceptance/automation/tests/documents.spec.ts`).

use super::*;

const TEMPLATES: &str = "document-templates";

/// `invoices` of `b` with one record; its id.
async fn invoice(h: &Harness) -> String {
    let fields = json!([{"name": "title", "type": "STRING"}, {"name": "number", "type": "STRING"}]);
    let path = definitions_path(&h.b, None);
    let (status, body) = h
        .call(
            Method::POST,
            &path,
            &h.b,
            Some(h.b.admin),
            Some(definition("invoices", fields)),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, body) = h
        .post(
            &h.b,
            h.b.admin,
            "invoices",
            json!({"title": "Acme", "number": "2026-1"}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    body["data"]["id"].as_str().unwrap().to_owned()
}

/// An active template `key` of `invoices`.
async fn template(h: &Harness, key: &str, active: bool) {
    let body = json!({"key": key, "label": "Invoice", "collection": "invoices", "active": active,
        "body": [{"type": "paragraph", "content": [{"type": "field", "path": "number"}]}]});
    let (status, body) = h.post(&h.b, h.b.admin, TEMPLATES, body).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}

fn generate(template: &str, record: &str, key: Option<&str>) -> Value {
    let mut attributes = json!({"template": template, "collection": "invoices", "record": record});
    if let Some(key) = key {
        attributes["idempotencyKey"] = json!(key);
    }
    json!({"data": {"type": "documents", "attributes": attributes}})
}

/// A stored document of `record`, as step 9 leaves it: one viewer page, the field `number` and
/// the record itself used.
struct Stored {
    id: Uuid,
}

async fn store(
    h: &Harness,
    record: &str,
    key: Option<&str>,
    field_id: Option<Uuid>,
    extra_record: Option<Uuid>,
) -> Stored {
    let id = Uuid::now_v7();
    let record: Uuid = record.parse().unwrap();
    let tenant = h.b.uuid();
    let generator = h.b.admin;
    let mut admin = h.tdb.admin().await;
    let pdf = b"%PDF-1.7 test".to_vec();
    sqlx::query(
        "INSERT INTO document (id, tenant_id, name, template, template_version, collection, record, locale, time_zone, \
         page_count, byte_size, sha256, viewer_pages, generated_by, generated_via, idempotency_key, stored_bytes) \
         VALUES ($1, $2, 'Invoice 2026-1.pdf', 'invoice', 1, 'invoices', $3, 'en_US', 'UTC', 1, $4, $5, 1, $6, 'api', $7, 1000)",
    )
    .bind(id)
    .bind(tenant)
    .bind(record)
    .bind(pdf.len() as i64)
    .bind(core_documents::sha256_hex(&pdf))
    .bind(generator)
    .bind(key)
    .execute(&mut admin)
    .await
    .unwrap();
    sqlx::query("INSERT INTO document_content (id, tenant_id, document_id, pdf) VALUES ($1, $2, $3, $4)")
        .bind(Uuid::now_v7())
        .bind(tenant)
        .bind(id)
        .bind(&pdf)
        .execute(&mut admin)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO document_page (id, tenant_id, document_id, number, width, height, png) VALUES ($1, $2, $3, 1, 794, 1123, $4)",
    )
    .bind(Uuid::now_v7())
    .bind(tenant)
    .bind(id)
    .bind(b"\x89PNG".to_vec())
    .execute(&mut admin)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO document_field (id, tenant_id, document_id, collection, field, field_id) VALUES ($1, $2, $3, 'invoices', 'number', $4)",
    )
    .bind(Uuid::now_v7())
    .bind(tenant)
    .bind(id)
    .bind(field_id)
    .execute(&mut admin)
    .await
    .unwrap();
    for used in std::iter::once(record).chain(extra_record) {
        sqlx::query(
            "INSERT INTO document_record (id, tenant_id, document_id, collection, record) VALUES ($1, $2, $3, 'invoices', $4)",
        )
        .bind(Uuid::now_v7())
        .bind(tenant)
        .bind(id)
        .bind(used)
        .execute(&mut admin)
        .await
        .unwrap();
    }
    sqlx::query(
        "INSERT INTO document_usage (id, tenant_id, bytes) VALUES ($1, $2, 1000) \
         ON CONFLICT (tenant_id) DO UPDATE SET bytes = document_usage.bytes + 1000",
    )
    .bind(Uuid::now_v7())
    .bind(tenant)
    .execute(&mut admin)
    .await
    .unwrap();
    Stored { id }
}

async fn field_id(h: &Harness, collection: &str, field: &str) -> Uuid {
    let collection = h.collection_id(&h.b, collection).await;
    let mut admin = h.tdb.admin().await;
    sqlx::query_scalar("SELECT id FROM field WHERE tenant_id = $1 AND collection_id = $2 AND name = $3")
        .bind(h.b.uuid())
        .bind(collection)
        .bind(field)
        .fetch_one(&mut admin)
        .await
        .unwrap()
}

fn documents_path(h: &Harness, rest: &str) -> String {
    format!("/{}/api/documents{rest}", h.b.slug)
}

/// Generate steps 1–4 and 8: the body, the caller's permission, the template, the record; past
/// them, a renderer that has not compiled yet answers `503` and spends no rate.
#[sqlx::test(migrations = false)]
async fn a_generation_checks_in_order(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let record = invoice(&h).await;
    template(&h, "invoice", true).await;
    template(&h, "draft", false).await;
    let admin = Some(h.b.admin);
    let path = documents_path(&h, "");

    let mut bad = generate("invoice", &record, None);
    bad["data"]["attributes"]["record"] = json!("x");
    let (status, body) = h.call(Method::POST, &path, &h.b, admin, Some(bad)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["errors"][0]["source"]["pointer"], "/data/attributes/record");

    let minimum = h.user(&h.b, "min@example.test", "Minimum Access").await;
    let (status, body) = h
        .call(
            Method::POST,
            &path,
            &h.b,
            Some(minimum),
            Some(generate("invoice", &record, None)),
        )
        .await;
    assert!(
        matches!(status, StatusCode::FORBIDDEN | StatusCode::UNAUTHORIZED),
        "{status} {body}"
    );

    for key in ["nope", "draft"] {
        let (status, body) = h
            .call(Method::POST, &path, &h.b, admin, Some(generate(key, &record, None)))
            .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
        assert_eq!(body["errors"][0]["code"], "DOCUMENT_TEMPLATE_UNAVAILABLE");
        assert_eq!(body["errors"][0]["source"]["pointer"], "/data/attributes/template");
    }

    let missing = Uuid::now_v7().to_string();
    let (status, body) = h
        .call(
            Method::POST,
            &path,
            &h.b,
            admin,
            Some(generate("invoice", &missing, None)),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");

    let response = h
        .send(
            Method::POST,
            &path,
            &h.b,
            admin,
            Some(generate("invoice", &record, None)),
        )
        .await;
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(response.headers()["retry-after"], "1");
    assert_eq!(response.headers()["cache-control"], "no-store");
    let (_, body) = read(response).await;
    assert_eq!(body["errors"][0]["code"], "DOCUMENT_RENDER_BUSY");
    assert_eq!(
        h.count("SELECT count(*) FROM document_attempt WHERE tenant_id = $1", &h.b)
            .await,
        0
    );
}

/// Generate step 5 (C16): the generator's key answers its document with `meta.replayed`; the
/// same key for another record is `409`.
#[sqlx::test(migrations = false)]
async fn a_repeated_key_answers_the_stored_document(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let record = invoice(&h).await;
    template(&h, "invoice", true).await;
    let stored = store(
        &h,
        &record,
        Some("click-1"),
        Some(field_id(&h, "invoices", "number").await),
        None,
    )
    .await;
    let path = documents_path(&h, "");
    let admin = Some(h.b.admin);

    let (status, body) = h
        .call(
            Method::POST,
            &path,
            &h.b,
            admin,
            Some(generate("invoice", &record, Some("click-1"))),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["id"], stored.id.to_string());
    assert_eq!(body["meta"]["replayed"], true);

    let (status, body) = h.post(&h.b, h.b.admin, "invoices", json!({"title": "Other"})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let other = body["data"]["id"].as_str().unwrap().to_owned();
    let (status, body) = h
        .call(
            Method::POST,
            &path,
            &h.b,
            admin,
            Some(generate("invoice", &other, Some("click-1"))),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["errors"][0]["code"], "IDEMPOTENCY_KEY_REUSED");
}

/// → Routes, C24, C26, C27: one document, its file, a page, the record's list, the refused
/// `PATCH`; another tenant's reader gets `404`.
#[sqlx::test(migrations = false)]
async fn a_reader_reads_the_document_its_file_and_pages(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let record = invoice(&h).await;
    let stored = store(&h, &record, None, Some(field_id(&h, "invoices", "number").await), None).await;
    let admin = h.b.admin;
    let one = documents_path(&h, &format!("/{}", stored.id));

    let (status, body) = h.get(&one, &h.b, admin).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let attributes = &body["data"]["attributes"];
    assert_eq!(attributes["name"], "Invoice 2026-1.pdf");
    assert_eq!(
        attributes["generatedBy"],
        json!({"type": "user", "id": admin.to_string()})
    );
    assert!(attributes.get("idempotencyKey").is_none());

    let response = h
        .send(Method::GET, &format!("{one}/file"), &h.b, Some(admin), None)
        .await;
    assert_eq!(response.status(), StatusCode::OK);
    let headers = response.headers().clone();
    assert_eq!(headers["content-type"], "application/pdf");
    assert_eq!(headers["x-content-type-options"], "nosniff");
    assert_eq!(headers["cache-control"], "no-store");
    assert!(
        headers["content-disposition"]
            .to_str()
            .unwrap()
            .starts_with("attachment; filename=\"Invoice 2026-1.pdf\"")
    );
    assert_eq!(&response.bytes().await.unwrap()[..], b"%PDF-1.7 test");

    let (status, body) = h.get(&format!("{one}/pages/1"), &h.b, admin).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["type"], "document-pages");
    assert!(
        body["data"]["attributes"]["image"]
            .as_str()
            .unwrap()
            .starts_with("data:image/png;base64,")
    );
    let (status, _) = h.get(&format!("{one}/pages/2"), &h.b, admin).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    // C27: one `document_view` window per reader and document.
    let (status, _) = h.get(&format!("{one}/pages/1"), &h.b, admin).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        h.count("SELECT count(*) FROM document_view WHERE tenant_id = $1", &h.b)
            .await,
        1
    );

    let list = documents_path(&h, &format!("?filter[collection]=invoices&filter[record]={record}"));
    let (status, body) = h.get(&list, &h.b, admin).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"].as_array().unwrap().len(), 1);
    let (status, body) = h
        .get(&documents_path(&h, "?filter[collection]=invoices"), &h.b, admin)
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");

    let patch = json!({"data": {"type": "documents", "id": stored.id.to_string(), "attributes": {"name": "x.pdf"}}});
    let (status, body) = h.call(Method::PATCH, &one, &h.b, Some(admin), Some(patch)).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["errors"][0]["code"], "DOCUMENT_IMMUTABLE");

    let elsewhere = format!("/{}/api/documents/{}", h.a.slug, stored.id);
    let (status, _) = h.get(&elsewhere, &h.a, h.a.admin).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

/// C24 (2) fails closed on a field that no longer exists; C28 lets such a document be deleted,
/// and the delete lowers the usage (C23).
#[sqlx::test(migrations = false)]
async fn a_document_whose_field_is_gone_is_hidden_and_deletable(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let record = invoice(&h).await;
    let stored = store(&h, &record, None, Some(Uuid::now_v7()), None).await;
    let one = documents_path(&h, &format!("/{}", stored.id));
    let (status, _) = h.get(&one, &h.b, h.b.admin).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, body) = h.call(Method::DELETE, &one, &h.b, Some(h.b.admin), None).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    assert_eq!(
        h.count("SELECT count(*) FROM document WHERE tenant_id = $1", &h.b)
            .await,
        0
    );
    assert_eq!(
        h.count(
            "SELECT coalesce(sum(bytes), 0)::bigint FROM document_usage WHERE tenant_id = $1",
            &h.b
        )
        .await,
        0
    );
}

/// C24 (3): a reader who reads the collection unrestricted still reads a document whose line
/// was deleted; a reader who cannot read the record gets `404` everywhere.
#[sqlx::test(migrations = false)]
async fn a_deleted_line_hides_nothing_from_an_unrestricted_reader(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let record = invoice(&h).await;
    let stored = store(
        &h,
        &record,
        None,
        Some(field_id(&h, "invoices", "number").await),
        Some(Uuid::now_v7()),
    )
    .await;
    let one = documents_path(&h, &format!("/{}", stored.id));
    let (status, body) = h.get(&one, &h.b, h.b.admin).await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let minimum = h.user(&h.b, "min@example.test", "Minimum Access").await;
    let (status, _) = h.get(&one, &h.b, minimum).await;
    assert!(
        matches!(
            status,
            StatusCode::NOT_FOUND | StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN
        ),
        "{status}"
    );
}
