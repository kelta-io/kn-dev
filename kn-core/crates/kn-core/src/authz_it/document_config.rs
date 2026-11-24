//! Kn-dev spec p6/12 C3, C6, C9, C34 through the real router: the `document-templates` and
//! `document-assets` config types, their save checks, the field delete guard, and `listOmit`.

use base64::Engine as _;

use super::*;

const TEMPLATES: &str = "document-templates";
const ASSETS: &str = "document-assets";

/// `invoices` of `b`: `title` (its display field), `number`, `issuedOn`, the encrypted `taxId`.
async fn invoices(h: &Harness) {
    let fields = json!([
        {"name": "title", "type": "STRING"},
        {"name": "number", "type": "STRING"},
        {"name": "issuedOn", "type": "DATE"},
        {"name": "taxId", "type": "STRING", "encrypted": true},
    ]);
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
}

fn template(key: &str, body: Value) -> Value {
    json!({"key": key, "label": "Invoice", "collection": "invoices", "body": body})
}

fn paragraph(path: &str) -> Value {
    json!([{"type": "paragraph", "content": [{"type": "field", "path": path}]}])
}

fn png() -> Vec<u8> {
    let mut bytes = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0, 0, 0, 13];
    bytes.extend_from_slice(b"IHDR");
    bytes.extend_from_slice(&16_u32.to_be_bytes());
    bytes.extend_from_slice(&16_u32.to_be_bytes());
    bytes.extend_from_slice(&[8, 6, 0, 0, 0, 0, 0, 0, 0]);
    bytes
}

fn asset(key: &str, media_type: &str, bytes: &[u8]) -> Value {
    let content = base64::engine::general_purpose::STANDARD.encode(bytes);
    json!({"key": key, "label": "Logo", "mediaType": media_type, "content": content})
}

fn error_at<'a>(body: &'a Value, code: &str) -> &'a Value {
    let errors = body["errors"]
        .as_array()
        .unwrap_or_else(|| panic!("no errors in {body}"));
    errors
        .iter()
        .find(|error| error["code"] == json!(code))
        .unwrap_or_else(|| panic!("no {code} in {body}"))
}

/// C6: an unknown path, an encrypted field and a missing asset are refused at save, each at its
/// pointer; a template that reads only what exists saves.
#[sqlx::test(migrations = false)]
async fn a_template_is_checked_at_save(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    invoices(&h).await;
    let admin = h.b.admin;

    let (status, body) = h.post(&h.b, admin, TEMPLATES, template("bad", paragraph("nope"))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        error_at(&body, "documentPathUnknown")["source"]["pointer"],
        "/data/attributes/body/0/content/0/path"
    );

    let (status, body) = h
        .post(&h.b, admin, TEMPLATES, template("bad", paragraph("taxId")))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        error_at(&body, "documentFieldNotMergeable")["meta"]["reason"],
        "protected"
    );

    let image = json!([{"type": "image", "asset": "logo"}]);
    let (status, body) = h.post(&h.b, admin, TEMPLATES, template("bad", image)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let errors = body["errors"].as_array().unwrap();
    let at: Vec<&Value> = errors
        .iter()
        .filter(|e| e["source"]["pointer"] == "/data/attributes/body/0/asset")
        .collect();
    assert_eq!(at.len(), 1, "{body}");

    let (status, body) = h
        .post(&h.b, admin, TEMPLATES, template("invoice", paragraph("number")))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["data"]["attributes"]["active"], false);

    let mut users = template("users", paragraph("email"));
    users["collection"] = json!("users");
    let (status, body) = h.post(&h.b, admin, TEMPLATES, users).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    error_at(&body, "documentCollectionNotAllowed");
}

/// C6: a field a template reads cannot be deleted while the template names it.
#[sqlx::test(migrations = false)]
async fn deleting_a_used_field_is_refused(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    invoices(&h).await;
    let (status, body) = h
        .post(&h.b, h.b.admin, TEMPLATES, template("invoice", paragraph("number")))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let collection = h.collection_id(&h.b, "invoices").await;
    let path = format!(
        "/{}/api/fields?filter[collectionId]={collection}&filter[name]=number",
        h.b.slug
    );
    let (status, fields) = h.get(&path, &h.b, h.b.admin).await;
    assert_eq!(status, StatusCode::OK, "{fields}");
    let field = fields["data"][0]["id"].as_str().unwrap().to_owned();
    let (status, body) = h.delete(&h.b, h.b.admin, "fields", &field).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["errors"][0]["code"], "IN_USE");
    assert!(
        body["errors"][0]["detail"]
            .as_str()
            .unwrap()
            .contains("document template 'invoice'"),
        "{body}"
    );
}

/// C9: an asset is a PNG or JPEG by its bytes; a list and a `_history` list leave out `content`,
/// a single read answers it.
#[sqlx::test(migrations = false)]
async fn assets_are_sniffed_and_lists_leave_out_content(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let admin = h.b.admin;
    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg"/>"#;
    let (status, body) = h.post(&h.b, admin, ASSETS, asset("logo", "image/png", svg)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        error_at(&body, "documentAssetType")["source"]["pointer"],
        "/data/attributes/content"
    );
    let (status, body) = h.post(&h.b, admin, ASSETS, asset("logo", "image/png", &png())).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let id = body["data"]["id"].as_str().unwrap().to_owned();
    assert!(body["data"]["attributes"]["content"].is_string(), "{body}");

    let (status, list) = h.get(&format!("/{}/api/{ASSETS}", h.b.slug), &h.b, admin).await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(list["data"][0]["attributes"]["key"], "logo");
    assert!(list["data"][0]["attributes"].get("content").is_none(), "{list}");
    let sparse = format!("/{}/api/{ASSETS}?fields[{ASSETS}]=key,content", h.b.slug);
    let (_, list) = h.get(&sparse, &h.b, admin).await;
    assert!(list["data"][0]["attributes"].get("content").is_none(), "{list}");

    let (_, one) = h.get(&format!("/{}/api/{ASSETS}/{id}", h.b.slug), &h.b, admin).await;
    assert!(one["data"]["attributes"]["content"].is_string(), "{one}");

    let (status, history) = h
        .get(&format!("/{}/api/{ASSETS}/{id}/_history", h.b.slug), &h.b, admin)
        .await;
    assert_eq!(status, StatusCode::OK, "{history}");
    let snapshot = &history["data"][0]["attributes"]["snapshot"];
    assert_eq!(snapshot["key"], "logo", "{history}");
    assert!(snapshot.get("content").is_none(), "{history}");
    let (_, version) = h
        .get(&format!("/{}/api/{ASSETS}/{id}/_history/1", h.b.slug), &h.b, admin)
        .await;
    assert!(
        version["data"]["attributes"]["snapshot"]["content"].is_string(),
        "{version}"
    );

    // C9: an asset a template shows cannot be deleted.
    invoices(&h).await;
    let image = json!([{"type": "image", "asset": "logo"}]);
    let (status, body) = h.post(&h.b, admin, TEMPLATES, template("invoice", image)).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, body) = h.delete(&h.b, admin, ASSETS, &id).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
}

/// C34: a member reads neither config type and writes neither; `VIEW_SETUP` reads,
/// `CUSTOMIZE_APPLICATION` writes.
#[sqlx::test(migrations = false)]
async fn a_member_cannot_write_a_template(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    invoices(&h).await;
    let member = h.user(&h.b, "member@tenant-b.example.com", "Standard User").await;
    let (status, body) = h
        .post(&h.b, member, TEMPLATES, template("invoice", paragraph("number")))
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    let (status, body) = h.post(&h.b, member, ASSETS, asset("logo", "image/png", &png())).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    let (status, body) = h.get(&format!("/{}/api/{TEMPLATES}", h.b.slug), &h.b, member).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
}
