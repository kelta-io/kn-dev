//! Kn-dev spec p6/12 → Routes, Generate steps 1–5 and 8, C24, C26–C28 through the real router.
//! A stored document is inserted as step 9 would leave it, so the reads, the list and the delete
//! run without a render; the test service never warms the renderer, so a generation past its
//! checks answers `503 DOCUMENT_RENDER_BUSY` (build notes B2). The render itself is the
//! acceptance suite's (`acceptance/automation/tests/documents.spec.ts`).

use super::*;

const TEMPLATES: &str = "document-templates";

/// `invoices` of `b` with one record; its id.
pub(super) async fn invoice(h: &Harness) -> String {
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
pub(super) async fn template(h: &Harness, key: &str, active: bool) {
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
    store_at(h, record, key, field_id, extra_record, h.b.uuid()).await
}

/// [`store`] of a record at `node`: the document sits at its record's node (kn-dev spec p9/06 R32).
async fn store_at(
    h: &Harness,
    record: &str,
    key: Option<&str>,
    field_id: Option<Uuid>,
    extra_record: Option<Uuid>,
    node: Uuid,
) -> Stored {
    let id = Uuid::now_v7();
    let record: Uuid = record.parse().unwrap();
    let tenant = h.b.uuid();
    let generator = h.b.admin;
    let mut admin = h.tdb.admin().await;
    let pdf = b"%PDF-1.7 test".to_vec();
    sqlx::query(
        "INSERT INTO document (id, tenant_id, name, template, template_version, collection, record, locale, time_zone, \
         page_count, byte_size, sha256, viewer_pages, generated_by, generated_via, idempotency_key, stored_bytes, \
         org_node_id) \
         VALUES ($1, $2, 'Invoice 2026-1.pdf', 'invoice', 1, 'invoices', $3, 'en_US', 'UTC', 1, $4, $5, 1, $6, 'api', $7, 1000, $8)",
    )
    .bind(id)
    .bind(tenant)
    .bind(record)
    .bind(pdf.len() as i64)
    .bind(core_documents::sha256_hex(&pdf))
    .bind(generator)
    .bind(key)
    .bind(node)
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

/// `invoices` with one record and a stored document of it: `(record, document)` (kn-dev spec
/// p9/06 R61's file read, `authz_it::ancestor_reads`).
pub(super) async fn stored_invoice(h: &Harness) -> (String, Uuid) {
    let record = invoice(h).await;
    let stored = store(h, &record, None, Some(field_id(h, "invoices", "number").await), None).await;
    (record, stored.id)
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

    let missing = wire_like(&record, Uuid::now_v7());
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

async fn audited(h: &Harness, event_type: &str, expected: usize) -> Vec<Value> {
    let mut last = Vec::new();
    for _ in 0..100 {
        let mut admin = h.tdb.admin().await;
        last = sqlx::query_scalar(
            "SELECT details FROM audit_event WHERE tenant_id = $1 AND event_type = $2 ORDER BY occurred_at, id",
        )
        .bind(h.b.uuid())
        .bind(event_type)
        .fetch_all(&mut admin)
        .await
        .unwrap();
        if last.len() >= expected {
            return last;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("{event_type}: {} of {expected}: {last:?}", last.len());
}

/// C30: the active templates of the collection whose permission the caller holds, by label;
/// the filter is required.
#[sqlx::test(migrations = false)]
async fn template_options_list_the_usable_templates(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    invoice(&h).await;
    template(&h, "invoice", true).await;
    template(&h, "draft", false).await;
    let body = json!({"key": "gated", "label": "A gated one", "collection": "invoices", "active": true,
        "permission": "MANAGE_USERS",
        "body": [{"type": "paragraph", "content": [{"type": "field", "path": "number"}]}]});
    let (status, body) = h.post(&h.b, h.b.admin, TEMPLATES, body).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");

    let path = format!(
        "/{}/api/document-template-options?filter[collection]=invoices",
        h.b.slug
    );
    let (status, body) = h.get(&path, &h.b, h.b.admin).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let keys: Vec<&str> = body["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|o| o["id"].as_str().unwrap())
        .collect();
    assert_eq!(keys, ["gated", "invoice"], "{body}");
    assert_eq!(body["data"][1]["type"], "document-template-options");
    assert_eq!(body["data"][1]["attributes"]["label"], "Invoice");

    let (status, body) = h
        .get(&format!("/{}/api/document-template-options", h.b.slug), &h.b, h.b.admin)
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let nowhere = format!("/{}/api/document-template-options?filter[collection]=nope", h.b.slug);
    let (status, body) = h.get(&nowhere, &h.b, h.b.admin).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"], json!([]));
}

/// → Preview steps 1–3: the body, an unknown saved key (`422`), an unsaved definition through
/// the save validator (`400` under `/data/attributes/definition`); past them, no compiled
/// renderer answers `503`.
#[sqlx::test(migrations = false)]
async fn a_preview_checks_its_body_and_template(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let record = invoice(&h).await;
    template(&h, "draft", false).await;
    let path = format!("/{}/api/document-previews", h.b.slug);
    let admin = Some(h.b.admin);
    let preview = |attributes: Value| json!({"data": {"type": "document-previews", "attributes": attributes}});

    let (status, body) = h
        .call(
            Method::POST,
            &path,
            &h.b,
            admin,
            Some(preview(json!({"record": record}))),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");

    let (status, body) = h
        .call(
            Method::POST,
            &path,
            &h.b,
            admin,
            Some(preview(json!({"template": "nope", "record": record}))),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["errors"][0]["code"], "DOCUMENT_TEMPLATE_UNAVAILABLE");

    let definition = json!({"key": "x", "label": "X", "collection": "invoices",
        "body": [{"type": "paragraph", "content": [{"type": "field", "path": "nope"}]}]});
    let (status, body) = h
        .call(
            Method::POST,
            &path,
            &h.b,
            admin,
            Some(preview(json!({"definition": definition, "record": record}))),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let at = body["errors"][0]["source"]["pointer"].as_str().unwrap();
    assert!(at.starts_with("/data/attributes/definition/body/0/content/0"), "{body}");

    // An inactive saved template previews (the editor's draft); the renderer is not compiled.
    let response = h
        .send(
            Method::POST,
            &path,
            &h.b,
            admin,
            Some(preview(json!({"template": "draft", "record": record}))),
        )
        .await;
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    let (_, body) = read(response).await;
    assert_eq!(body["errors"][0]["code"], "DOCUMENT_RENDER_BUSY");
}

/// `id` as a wire id with the prefix of `record`'s collection, which the harness read as a UUID.
fn wire_like(record: &str, id: Uuid) -> String {
    let (prefix, _) = kn_wire_id::decode(&crate::testing::rewire(record)).unwrap();
    kn_wire_id::encode(prefix, id)
}

/// Kn-dev spec p10/09 R14, R21-R23, R26: the documents routes speak wire ids alone. Every answer is
/// read as sent, since the harness turns wire ids into UUIDs, and no id in it is bare.
#[sqlx::test(migrations = false)]
async fn documents_speak_wire_ids(pool: PgPoolOptions, connect: PgConnectOptions) {
    async fn exact(h: &Harness, method: Method, path: &str, body: Option<Value>) -> (StatusCode, Value) {
        read_exact(h.send_exact(method, path, &h.b, Some(h.b.admin), body).await).await
    }
    let h = Harness::new(pool, connect).await;
    let bare = invoice(&h).await;
    let record = crate::testing::rewire(&bare);
    assert!(kn_wire_id::decode(&record).is_ok(), "{record}");
    template(&h, "invoice", true).await;
    let number = field_id(&h, "invoices", "number").await;
    let first = store(&h, &bare, Some("click-1"), Some(number), None).await;
    let run = Uuid::now_v7();
    sqlx::query("UPDATE document SET generated_via = 'flow', flow_run = $2, actor_via = $3 WHERE id = $1")
        .bind(first.id)
        .bind(run)
        .bind(h.b.admin)
        .execute(&mut h.tdb.admin().await)
        .await
        .unwrap();
    let second = store(&h, &bare, None, Some(number), None).await;
    let (first_id, second_id) = (crate::documents::wire(first.id), crate::documents::wire(second.id));
    assert!(first_id.starts_with("gdo_"));

    let one = documents_path(&h, &format!("/{first_id}"));
    let (status, body) = exact(&h, Method::GET, &one, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let user = h.registry.prefixes().wire("users", &h.b.admin.to_string());
    assert_eq!(body["data"]["id"], first_id);
    assert_eq!(body["data"]["links"]["self"], one);
    assert_eq!(body["data"]["attributes"]["record"], record);
    assert_eq!(
        body["data"]["attributes"]["generatedBy"],
        json!({"type": "user", "id": user, "actorVia": user})
    );
    assert_eq!(
        body["data"]["attributes"]["flowRun"],
        h.registry.prefixes().wire("flow-runs", &run.to_string())
    );
    let (status, body) = exact(&h, Method::GET, &format!("{one}/pages/1"), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["id"], format!("{first_id}:1"));

    // The list, and its `next` link as the client follows it.
    let list = documents_path(
        &h,
        &format!("?filter%5Bcollection%5D=invoices&filter%5Brecord%5D={record}&page%5Bsize%5D=1"),
    );
    let (status, body) = exact(&h, Method::GET, &list, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"][0]["id"], second_id);
    assert_eq!(body["data"][0]["attributes"]["record"], record);
    let next = body["links"]["next"].as_str().unwrap().to_owned();
    let (status, body) = exact(&h, Method::GET, &next, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"][0]["id"], first_id);

    // A replay answers the document it stored.
    let path = documents_path(&h, "");
    let again = generate("invoice", &record, Some("click-1"));
    let (status, body) = exact(&h, Method::POST, &path, Some(again)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["id"], first_id);
    assert_eq!(body["data"]["attributes"]["record"], record);

    // Refused: a bare UUID everywhere, and another collection's prefix.
    let bare_path = documents_path(&h, &format!("/{}", first.id));
    let (status, _) = exact(&h, Method::GET, &bare_path, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    for (sent, reason) in [(bare.as_str(), "bareUuid"), (user.as_str(), "wrongIdPrefix")] {
        let body = generate("invoice", sent, None);
        let (status, body) = exact(&h, Method::POST, &path, Some(body)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert_eq!(body["errors"][0]["code"], "INVALID_ID");
        assert_eq!(body["errors"][0]["source"]["pointer"], "/data/attributes/record");
        assert_eq!(body["errors"][0]["meta"]["reason"], reason);
        let list = documents_path(
            &h,
            &format!("?filter%5Bcollection%5D=invoices&filter%5Brecord%5D={sent}"),
        );
        let (status, body) = exact(&h, Method::GET, &list, None).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert_eq!(body["errors"][0]["code"], "INVALID_QUERY");
        assert_eq!(body["errors"][0]["source"]["parameter"], "filter[record]");
        assert_eq!(body["errors"][0]["meta"]["reason"], reason);
    }
}

/// C28: a record's delete deletes its documents (not those that only used it), lowers the usage
/// and writes `document.deleted` with `reason: record-deleted`.
#[sqlx::test(migrations = false)]
async fn a_record_delete_deletes_its_documents(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let record = invoice(&h).await;
    let (status, body) = h.post(&h.b, h.b.admin, "invoices", json!({"title": "Other"})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let other = body["data"]["id"].as_str().unwrap().to_owned();
    let number = field_id(&h, "invoices", "number").await;
    store(&h, &record, None, Some(number), None).await;
    let kept = store(&h, &other, None, Some(number), Some(record.parse().unwrap())).await;

    let (status, body) = h.delete(&h.b, h.b.admin, "invoices", &record).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let mut admin = h.tdb.admin().await;
    let left: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM document WHERE tenant_id = $1")
        .bind(h.b.uuid())
        .fetch_all(&mut admin)
        .await
        .unwrap();
    assert_eq!(left, [kept.id]);
    assert_eq!(
        h.count(
            "SELECT coalesce(sum(bytes), 0)::bigint FROM document_usage WHERE tenant_id = $1",
            &h.b
        )
        .await,
        1000
    );
    let events = audited(&h, "document.deleted", 1).await;
    assert_eq!(events[0]["reason"], "record-deleted");
    assert_eq!(events[0]["record"], record);
}

/// C28: a collection's delete deletes its collection's documents.
#[sqlx::test(migrations = false)]
async fn a_collection_delete_deletes_its_documents(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let record = invoice(&h).await;
    store(&h, &record, None, Some(field_id(&h, "invoices", "number").await), None).await;
    let invoices = h.collection_id(&h.b, "invoices").await;
    let path = api_path(&h.b, &format!("collections/{invoices}?confirmDestructive=true"));
    let (status, body) = h.call(Method::DELETE, &path, &h.b, Some(h.b.admin), None).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    assert_eq!(
        h.count("SELECT count(*) FROM document WHERE tenant_id = $1", &h.b)
            .await,
        0
    );
    let events = audited(&h, "document.deleted", 1).await;
    assert_eq!(events[0]["reason"], "collection-deleted");
}

/// C28: retention deletes documents past the window (`reason: retention`) and attempt rows past
/// the hour; a newer document stays.
#[sqlx::test(migrations = false)]
async fn retention_deletes_old_documents_and_attempts(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::with_settings(
        pool,
        connect,
        &[
            ("documents.retention.max-age-days", "1"),
            ("documents.retention.dry-run", "false"),
        ],
    )
    .await;
    h.off_the_clock(&["documents-retention"]).await;
    let record = invoice(&h).await;
    let number = field_id(&h, "invoices", "number").await;
    let old = store(&h, &record, None, Some(number), None).await;
    let new = store(&h, &record, None, Some(number), None).await;
    let mut admin = h.tdb.admin().await;
    sqlx::query("UPDATE document SET created_at = now() - interval '2 days' WHERE id = $1")
        .bind(old.id)
        .execute(&mut admin)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO document_attempt (id, tenant_id, user_id, via, created_at) \
         VALUES ($1, $2, $3, 'api', now() - interval '2 hours'), ($4, $2, $3, 'api', now())",
    )
    .bind(Uuid::now_v7())
    .bind(h.b.uuid())
    .bind(h.b.admin)
    .bind(Uuid::now_v7())
    .execute(&mut admin)
    .await
    .unwrap();

    let (status, body) = h
        .get(
            &format!("/{}/api/scheduled-jobs?filter[name][eq]=documents-retention", h.b.slug),
            &h.b,
            h.b.admin,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let job = body["data"][0]["id"].as_str().unwrap().to_owned();
    let run = json!({"data": {"type": "job-runs", "relationships": {
        "scheduledJob": {"data": {"type": "scheduled-jobs", "id": job}}}}});
    let (status, created) = h
        .call(
            Method::POST,
            &format!("/{}/api/job-runs", h.b.slug),
            &h.b,
            Some(h.b.admin),
            Some(run),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let run: Uuid = created["data"]["id"].as_str().unwrap().parse().unwrap();
    let mut output = Value::Null;
    for _ in 0..600 {
        let row: (String, Option<Value>) = sqlx::query_as("SELECT status, output FROM job_run WHERE id = $1")
            .bind(run)
            .fetch_one(&mut admin)
            .await
            .unwrap();
        if matches!(row.0.as_str(), "SUCCEEDED" | "FAILED") {
            assert_eq!(row.0, "SUCCEEDED");
            output = row.1.unwrap_or(Value::Null);
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(output["deleted"], 1, "{output}");
    assert_eq!(output["dryRun"], false, "{output}");
    let left: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM document WHERE tenant_id = $1")
        .bind(h.b.uuid())
        .fetch_all(&mut admin)
        .await
        .unwrap();
    assert_eq!(left, [new.id]);
    assert_eq!(
        h.count("SELECT count(*) FROM document_attempt WHERE tenant_id = $1", &h.b)
            .await,
        1
    );
    let events = audited(&h, "document.deleted", 1).await;
    assert_eq!(events[0]["reason"], "retention");
}

/// C28: a master-detail cascade deletes the documents of every detail record it deletes.
#[sqlx::test(migrations = false)]
async fn a_master_detail_cascade_deletes_its_documents(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let record = invoice(&h).await;
    let fields = json!([{"name": "title", "type": "STRING"},
        {"name": "invoice", "type": "MASTER_DETAIL", "reference": {"collection": "invoices", "inverseName": "lines"}}]);
    let path = definitions_path(&h.b, None);
    let (status, body) = h
        .call(
            Method::POST,
            &path,
            &h.b,
            Some(h.b.admin),
            Some(definition("invoice_lines", fields)),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let mut line = create_body("invoice_lines", json!({"title": "One"}));
    line["data"]["relationships"] = json!({"invoice": {"data": {"type": "invoices", "id": record}}});
    let (status, body) = h
        .call(
            Method::POST,
            &api_path(&h.b, "invoice_lines"),
            &h.b,
            Some(h.b.admin),
            Some(line),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let line: Uuid = body["data"]["id"].as_str().unwrap().parse().unwrap();
    let stored = store(&h, &record, None, None, None).await;
    let mut admin = h.tdb.admin().await;
    sqlx::query("UPDATE document SET collection = 'invoice_lines', record = $2 WHERE id = $1")
        .bind(stored.id)
        .bind(line)
        .execute(&mut admin)
        .await
        .unwrap();

    let (status, body) = h.delete(&h.b, h.b.admin, "invoices", &record).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    assert_eq!(
        h.count("SELECT count(*) FROM document WHERE tenant_id = $1", &h.b)
            .await,
        0
    );
    let events = audited(&h, "document.deleted", 1).await;
    assert_eq!(events[0]["reason"], "record-deleted");
    assert_eq!(events[0]["collection"], "invoice_lines");
}

/// A manual flow of one `document.generate` task on `invoices`, with no retry: its id.
async fn document_flow(h: &Harness, name: &str, parameters: Value) -> String {
    let definition = json!({"startAt": "Generate", "states": {"Generate": {"type": "task",
        "tool": "document.generate", "parameters": parameters, "retry": [], "resultPath": "$.document", "end": true}}});
    let body = json!({"name": name, "displayName": name, "trigger": {"type": "manual", "config": {}},
        "definition": definition, "active": true});
    let (status, body) = h.post(&h.b, h.b.admin, "flows", body).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    body["data"]["id"].as_str().unwrap().to_owned()
}

/// Runs `flow` as `user` with `input` to its end: the run's attributes.
pub(super) async fn run_flow(h: &Harness, flow: &str, user: Uuid, input: Value) -> Value {
    let body = json!({"data": {"type": "flow-runs", "attributes": {"input": input},
        "relationships": {"flow": {"data": {"type": "flows", "id": flow}}}}});
    start_run(h, user, body).await
}

/// Starts a run from `body` as `user` and waits for its end: the run's attributes, `id` included.
async fn start_run(h: &Harness, user: Uuid, body: Value) -> Value {
    let (status, body) = h
        .call(Method::POST, &api_path(&h.b, "flow-runs"), &h.b, Some(user), Some(body))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let id = body["data"]["id"].as_str().unwrap().to_owned();
    let path = api_path(&h.b, &format!("flow-runs/{id}"));
    for _ in 0..300 {
        let (status, body) = h.get(&path, &h.b, h.b.admin).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let attributes = &body["data"]["attributes"];
        if ["SUCCEEDED", "FAILED", "CANCELLED"].contains(&attributes["status"].as_str().unwrap_or_default()) {
            let mut ended = attributes.clone();
            ended["id"] = json!(id);
            return ended;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("the run {id} did not end");
}

pub(super) fn error_name(run: &Value) -> &str {
    run["error"]["name"].as_str().unwrap_or_default()
}

/// C10, C29: the tool generates as the run's identity: without `GENERATE_DOCUMENTS` it is
/// `Document.Forbidden`; with it the run gets past every check to the renderer, which the test
/// service never compiles (`Document.Busy`); an inactive run-as user is `Record.ActorUnavailable`.
#[sqlx::test(migrations = false)]
async fn a_flow_generates_as_the_run_identity(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let record = invoice(&h).await;
    template(&h, "invoice", true).await;
    let flow = document_flow(
        &h,
        "make-invoice",
        json!({"template": "invoice", "record.$": "$.input.record"}),
    )
    .await;
    let admin = h.b.admin;
    let (status, body) = h.post(&h.b, admin, "profiles", json!({"name": "Runner"})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let profile = body["data"]["id"].as_str().unwrap().to_owned();
    for permission in ["API_ACCESS", "MANAGE_WORKFLOWS"] {
        let grant = json!({"profileId": profile, "permissionName": permission});
        let (status, body) = h.post(&h.b, admin, "profile-system-permissions", grant).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    for collection in ["invoices", "users"] {
        let object =
            json!({"profileId": profile, "collectionId": h.collection_id(&h.b, collection).await, "canRead": true});
        let (status, body) = h.post(&h.b, admin, "profile-object-permissions", object).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    let user = h.user(&h.b, "runner@tenant-b.example.com", "Runner").await;
    super::record_tools::converged(&h, user, |access| {
        access["objectPermissions"]["invoices"]["canRead"] == true
    })
    .await;

    let run = run_flow(&h, &flow, user, json!({"record": record})).await;
    assert_eq!(error_name(&run), crate::record_tools::documents::FORBIDDEN, "{run}");

    let grant = json!({"profileId": profile, "permissionName": "GENERATE_DOCUMENTS"});
    let (status, body) = h.post(&h.b, admin, "profile-system-permissions", grant).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    super::record_tools::converged(&h, user, |access| {
        access["systemPermissions"]["GENERATE_DOCUMENTS"] == true
    })
    .await;
    let busy = run_flow(&h, &flow, user, json!({"record": record})).await;
    assert_eq!(error_name(&busy), crate::record_tools::documents::BUSY, "{busy}");
    let run = run_flow(&h, &flow, user, json!({"record": Uuid::now_v7()})).await;
    assert_eq!(error_name(&run), crate::record_tools::documents::NOT_FOUND, "{run}");
    assert_eq!(
        h.count("SELECT count(*) FROM document WHERE tenant_id = $1", &h.b)
            .await,
        0
    );

    h.write_user(&h.b, &PLATFORM, Some(user), json!({"status": "INACTIVE"}))
        .await
        .unwrap();
    // A retry keeps the run's actor and its assignment: an inactive actor's assignment has ended,
    // so the run ends before its first step (kn-dev spec p9/06 R4, Q1).
    let retry = json!({"data": {"type": "flow-runs", "attributes": {"mode": "full"},
        "relationships": {"retryOf": {"data": {"type": "flow-runs", "id": busy["id"]}}}}});
    let run = start_run(&h, admin, retry).await;
    assert_eq!(error_name(&run), core_flows::errors::ORG_CONTEXT_ENDED, "{run}");
    assert_eq!(run["error"]["details"]["reason"], "assignment-ended", "{run}");
}

/// C29: every run checks flow access on the template's collections, whatever saved the flow; a
/// literal template whose collection flows may not read is refused at the flow's save.
#[sqlx::test(migrations = false)]
async fn document_generate_checks_flow_access_at_run(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let record = invoice(&h).await;
    template(&h, "invoice", true).await;
    let literal = document_flow(
        &h,
        "literal",
        json!({"template": "invoice", "record.$": "$.input.record"}),
    )
    .await;
    let dynamic = document_flow(
        &h,
        "dynamic",
        json!({"template.$": "$.input.template", "record.$": "$.input.record"}),
    )
    .await;
    let invoices = h.collection_id(&h.b, "invoices").await;
    let (status, body) = h
        .patch(
            &h.b,
            h.b.admin,
            "collections",
            &invoices.to_string(),
            json!({"flowAccess": "none"}),
        )
        .await;
    assert!(status.is_success(), "{body}");
    for flow in [&literal, &dynamic] {
        let mut refused = Value::Null;
        for _ in 0..50 {
            refused = run_flow(&h, flow, h.b.admin, json!({"record": record, "template": "invoice"})).await;
            if error_name(&refused) == crate::record_tools::documents::FORBIDDEN {
                break;
            }
        }
        assert_eq!(
            error_name(&refused),
            crate::record_tools::documents::FORBIDDEN,
            "{refused}"
        );
    }

    let definition = json!({"startAt": "Generate", "states": {"Generate": {"type": "task",
        "tool": "document.generate", "parameters": {"template": "invoice", "record.$": "$.input.record"}, "end": true}}});
    let body = json!({"name": "refused", "displayName": "refused", "trigger": {"type": "manual", "config": {}},
        "definition": definition, "active": true});
    let (status, body) = h.post(&h.b, h.b.admin, "flows", body).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["errors"][0]["code"], "FLOW_PARAMETERS_INVALID", "{body}");
    assert_eq!(
        body["errors"][0]["source"]["pointer"], "/data/attributes/definition/states/Generate/parameters/template",
        "{body}"
    );
}

/// A member of `b` on System Administrator assigned at a new region `North`, and the regions:
/// (the member, North's binding, North, South).
pub(super) async fn north_member(h: &Harness) -> (Uuid, kn_service::assertion::Binding, Uuid, Uuid) {
    let north = h.region_node(&h.b, "North").await;
    let south = h.region_node(&h.b, "South").await;
    let member = h
        .user(&h.b, "member@tenant-b.example.com", "System Administrator")
        .await;
    let administrator = h.profile(&h.b, "System Administrator").await;
    let (status, body) = h.assign(&h.b, h.b.admin, member, north, administrator).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let binding = kn_service::assertion::Binding {
        node: north,
        assignment: crate::testing::parse_any(body["data"]["id"].as_str().unwrap()).unwrap(),
    };
    (member, binding, north, south)
}

/// An `invoices` record of `b` at `node`, written by its admin at the root: its id.
async fn invoice_at(h: &Harness, number: &str, node: Uuid) -> String {
    let body = json!({"data": {"type": "invoices", "attributes": {"title": "Acme", "number": number},
        "relationships": {"orgNode": {"data": {"type": "org-nodes", "id": node}}}}});
    let (status, body) = h
        .call(
            Method::POST,
            &api_path(&h.b, "invoices"),
            &h.b,
            Some(h.b.admin),
            Some(body),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    body["data"]["id"].as_str().unwrap().to_owned()
}

/// Kn-dev spec p9/06 R32: a document sits at its record's node. A generation runs in the caller's
/// bound transaction, so a record outside its reach is `404` and one inside gets past every check
/// (to the renderer, which the test service never compiles: `503`). Step 9 stores the record's
/// node (`store::record_node`). A stored document is read only in reach: `404` from a sibling,
/// absent from its list, served at its node and to the root.
#[sqlx::test(migrations = false)]
async fn document_sits_at_the_records_node(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    invoice(&h).await;
    template(&h, "invoice", true).await;
    let (member, at_north, north, south) = north_member(&h).await;
    let in_north = invoice_at(&h, "N-1", north).await;
    let in_south = invoice_at(&h, "S-1", south).await;
    let path = documents_path(&h, "");

    let (status, body) = h
        .call_bound(
            at_north,
            Method::POST,
            &path,
            &h.b,
            member,
            Some(generate("invoice", &in_south, None)),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "a sibling's record: {body}");
    let (status, body) = h
        .call_bound(
            at_north,
            Method::POST,
            &path,
            &h.b,
            member,
            Some(generate("invoice", &in_north, None)),
        )
        .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert_eq!(body["errors"][0]["code"], "DOCUMENT_RENDER_BUSY", "{body}");

    // Step 9's node: the record's, read in the generation's transaction.
    let scope = h.scope(&h.b).await;
    let mut tx =
        h.db.begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    for (record, node) in [(&in_north, north), (&in_south, south)] {
        let found = crate::documents::store::record_node(&mut tx, "invoices", record.parse().unwrap())
            .await
            .unwrap();
        assert_eq!(found, Some(node));
    }
    assert_eq!(
        crate::documents::store::record_node(&mut tx, "invoices", Uuid::now_v7())
            .await
            .unwrap(),
        None
    );
    tx.rollback().await.unwrap();

    let north_doc = store_at(&h, &in_north, None, None, None, north).await;
    let south_doc = store_at(&h, &in_south, None, None, None, south).await;
    let (status, body) = h
        .call_bound(
            at_north,
            Method::GET,
            &documents_path(&h, &format!("/{}", south_doc.id)),
            &h.b,
            member,
            None,
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    let (status, body) = h
        .call_bound(
            at_north,
            Method::GET,
            &documents_path(&h, &format!("/{}", north_doc.id)),
            &h.b,
            member,
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let list = |record: &str| documents_path(&h, &format!("?filter[collection]=invoices&filter[record]={record}"));
    let (status, body) = h
        .call_bound(at_north, Method::GET, &list(&in_north), &h.b, member, None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let listed: Vec<&str> = body["data"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|d| d["id"].as_str())
        .collect();
    assert_eq!(listed, [north_doc.id.to_string()], "{body}");
    let (status, body) = h
        .call_bound(at_north, Method::GET, &list(&in_south), &h.b, member, None)
        .await;
    assert!(
        status == StatusCode::NOT_FOUND || body["data"].as_array().is_some_and(Vec::is_empty),
        "a sibling's documents are not listed: {status} {body}"
    );
    let (status, body) = h
        .get(&documents_path(&h, &format!("/{}", south_doc.id)), &h.b, h.b.admin)
        .await;
    assert_eq!(status, StatusCode::OK, "the root reads it: {body}");
}

/// Kn-dev spec p9/06 R32, R18: `document.generate` runs at the run's node, as its assignment: a
/// step of a run at North (its transaction bound there, as the engine binds it) finds no South
/// record (`Document.NotFound`) and gets past every check for a North one (`Document.Busy`, the
/// renderer never compiled here).
#[sqlx::test(migrations = false)]
async fn flow_tool_reads_at_the_runs_node(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    invoice(&h).await;
    template(&h, "invoice", true).await;
    let (member, at_north, north, south) = north_member(&h).await;
    let in_north = invoice_at(&h, "N-1", north).await;
    let in_south = invoice_at(&h, "S-1", south).await;
    let (records, _) = super::run_identity::state(&h).await;
    let sandbox = core_wasm::Sandbox::start(&crate::testing::test_wasm_bootstrap()).unwrap();
    let renderers = core_documents::engine::Renderers::new(sandbox);
    let tool =
        crate::record_tools::documents::tool(crate::documents::Documents::new(records, h.emitter.clone(), renderers));
    let scope = h.scope(&h.b).await;
    let mut tx =
        h.db.begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let context = kn_jobs::NodeContext::narrowed(&mut tx, north, Some(at_north.assignment), jiff::Timestamp::now())
        .await
        .unwrap();
    tx.rollback().await.unwrap();
    let generate = |record: String| {
        let tool = tool.clone();
        let scope = &scope;
        let db = h.db.clone();
        async move {
            let parameters = json!({"template": "invoice", "record": crate::testing::rewire(&record)});
            let call = core_flow_runs::ToolCall {
                tenant: scope,
                run_id: Uuid::now_v7(),
                step_id: Uuid::now_v7(),
                call_id: Uuid::now_v7(),
                flow_id: None,
                record: None,
                deadline: tokio::time::Instant::now() + Duration::from_secs(30),
                root_run_id: Uuid::now_v7(),
                actor: Some(member),
                parameters: &parameters,
                written: Some(&parameters),
                context: Some(context),
                actor_via: None,
            };
            let prepared = tool.prepare(call).await?;
            let mut tx = db.begin_tenant(scope, context.binding()).await.unwrap();
            let answer = prepared.call(&mut tx).await;
            tx.rollback().await.unwrap();
            answer
        }
    };
    let error = generate(in_south).await.err().unwrap();
    assert_eq!(error.name, crate::record_tools::documents::NOT_FOUND, "{error:?}");
    let error = generate(in_north).await.err().unwrap();
    assert_eq!(error.name, crate::record_tools::documents::BUSY, "{error:?}");
}

/// Kn-dev spec p9/06 R11, R18: a run acts through its stored assignment wherever that assignment
/// covers the run's node. The admin's root assignment narrowed to North reads North's record
/// (`Document.Busy`, past every check) and not South's; the member's North assignment at South,
/// which it does not cover, is no caller at all (`Record.ActorUnavailable`).
#[sqlx::test(migrations = false)]
async fn flow_tool_acts_through_a_covering_assignment(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    invoice(&h).await;
    template(&h, "invoice", true).await;
    let (member, at_north, north, south) = north_member(&h).await;
    let in_north = invoice_at(&h, "N-1", north).await;
    let in_south = invoice_at(&h, "S-1", south).await;
    let (root_assignment, _, _) = h.assignment_at(&h.b, h.b.admin, h.b.uuid()).await.unwrap();
    let (records, _) = super::run_identity::state(&h).await;
    let sandbox = core_wasm::Sandbox::start(&crate::testing::test_wasm_bootstrap()).unwrap();
    let renderers = core_documents::engine::Renderers::new(sandbox);
    let tool =
        crate::record_tools::documents::tool(crate::documents::Documents::new(records, h.emitter.clone(), renderers));
    let scope = h.scope(&h.b).await;
    let narrowed = |node: Uuid, assignment: Uuid| {
        let db = h.db.clone();
        let scope = &scope;
        async move {
            let mut tx = db.begin_tenant(scope, kn_db::NodeBinding::root("test")).await.unwrap();
            let context = kn_jobs::NodeContext::narrowed(&mut tx, node, Some(assignment), jiff::Timestamp::now())
                .await
                .unwrap();
            tx.rollback().await.unwrap();
            context
        }
    };
    let generate = |actor: Uuid, context: kn_jobs::NodeContext, record: String| {
        let tool = tool.clone();
        let scope = &scope;
        let db = h.db.clone();
        async move {
            let parameters = json!({"template": "invoice", "record": crate::testing::rewire(&record)});
            let call = core_flow_runs::ToolCall {
                tenant: scope,
                run_id: Uuid::now_v7(),
                step_id: Uuid::now_v7(),
                call_id: Uuid::now_v7(),
                flow_id: None,
                record: None,
                deadline: tokio::time::Instant::now() + Duration::from_secs(30),
                root_run_id: Uuid::now_v7(),
                actor: Some(actor),
                parameters: &parameters,
                written: Some(&parameters),
                context: Some(context),
                actor_via: None,
            };
            let prepared = tool.prepare(call).await?;
            let mut tx = db.begin_tenant(scope, context.binding()).await.unwrap();
            let answer = prepared.call(&mut tx).await;
            tx.rollback().await.unwrap();
            answer
        }
    };
    let at_north_as_root = narrowed(north, root_assignment).await;
    let error = generate(h.b.admin, at_north_as_root, in_north.clone())
        .await
        .err()
        .unwrap();
    assert_eq!(error.name, crate::record_tools::documents::BUSY, "{error:?}");
    let error = generate(h.b.admin, at_north_as_root, in_south.clone())
        .await
        .err()
        .unwrap();
    assert_eq!(error.name, crate::record_tools::documents::NOT_FOUND, "{error:?}");
    let not_covered = narrowed(south, at_north.assignment).await;
    let error = generate(member, not_covered, in_south).await.err().unwrap();
    assert_eq!(error.name, crate::record_tools::ACTOR_UNAVAILABLE, "{error:?}");
}

/// Kn-dev spec p9/06 R18 with p9/03 R36: a record tool of a run below the root is refused a `root`
/// system collection (`Record.Forbidden`, `details.reason` `root-collection`), as the HTTP route
/// refuses it; the same call at the root reads it.
#[sqlx::test(migrations = false)]
async fn record_tool_below_the_root_is_refused_a_root_collection(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (member, at_north, _, _) = north_member(&h).await;
    let (records, _) = super::run_identity::state(&h).await;
    let tools = crate::record_tools::tools(records);
    let tool = tools.get_step(crate::record_tools::QUERY).unwrap();
    let scope = h.scope(&h.b).await;
    let mut tx =
        h.db.begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let at_north = kn_jobs::NodeContext::narrowed(
        &mut tx,
        at_north.node,
        Some(at_north.assignment),
        jiff::Timestamp::now(),
    )
    .await
    .unwrap();
    tx.rollback().await.unwrap();
    let query = |actor: Uuid, context: Option<kn_jobs::NodeContext>| {
        let tool = tool.clone();
        let scope = &scope;
        let db = h.db.clone();
        async move {
            let parameters = json!({"collection": "users", "pageSize": 1});
            let call = core_flow_runs::ToolCall {
                tenant: scope,
                run_id: Uuid::now_v7(),
                step_id: Uuid::now_v7(),
                call_id: Uuid::now_v7(),
                flow_id: None,
                record: None,
                deadline: tokio::time::Instant::now() + Duration::from_secs(30),
                root_run_id: Uuid::now_v7(),
                actor: Some(actor),
                parameters: &parameters,
                written: Some(&parameters),
                context,
                actor_via: None,
            };
            let prepared = tool.prepare(call).await?;
            let binding = context.map_or(kn_db::NodeBinding::root("test"), |context| context.binding());
            let mut tx = db.begin_tenant(scope, binding).await.unwrap();
            let answer = prepared.call(&mut tx).await;
            tx.rollback().await.unwrap();
            answer
        }
    };
    let error = query(member, Some(at_north)).await.err().unwrap();
    assert_eq!(error.name, crate::record_tools::FORBIDDEN, "{error:?}");
    assert_eq!(
        error.facts.as_ref().map(|f| &f["reason"]),
        Some(&serde_json::json!(crate::record_tools::ROOT_COLLECTION)),
        "{error:?}"
    );
    let mut attempts = 0;
    loop {
        match query(h.b.admin, None).await {
            Ok(_) => break,
            Err(error) if error.name == crate::record_tools::BUSY && attempts < 50 => {
                attempts += 1;
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            Err(error) => panic!("the root reads users: {error:?}"),
        }
    }
}
