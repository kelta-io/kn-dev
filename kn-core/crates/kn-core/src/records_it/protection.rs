//! Integration tests of slice p2/21 (spec p2/21 §6) through the record routes on a migrated
//! database, with the real ring. The spec's `core_query::it::…` and `core_api::records::it::…`
//! tests live here, for the reason at the top of this module's parent.

use std::fmt::Write as _;

use core_metadata::protection::slot;
use sqlx::{Postgres, QueryBuilder};
use tracing::field::{Field, Visit};
use tracing_subscriber::Layer;
use tracing_subscriber::layer::{Context, SubscriberExt as _};

use super::*;

const SENTINEL: &str = "p221-sentinel-value";

/// `vault`: a plain `name` and `size`, an encrypted `note` and a `secret` `token`.
async fn vault(h: &Harness) {
    h.define(
        "vault",
        Some("name"),
        json!([
            {"name": "name", "type": "STRING", "required": true},
            {"name": "size", "type": "INTEGER"},
            {"name": "note", "type": "STRING", "encrypted": true},
            {"name": "token", "type": "STRING", "classification": "secret"},
        ]),
        true,
    )
    .await;
}

async fn entry(h: &Harness, name: &str) -> String {
    let created = h
        .create(
            "vault",
            json!({"name": name, "size": 5, "note": SENTINEL, "token": SENTINEL}),
        )
        .await;
    created["id"].as_str().unwrap().to_owned()
}

fn table(h: &Harness, collection: &str) -> String {
    format!("\"{}\".\"{collection}\"", h.scope.data_schema().as_str())
}

async fn stored(h: &Harness, collection: &str, column: &str, id: &str) -> Option<Vec<u8>> {
    let mut admin = h.tdb.admin().await;
    let mut query =
        QueryBuilder::<Postgres>::new(format!("SELECT \"{column}\" FROM {} WHERE id = ", table(h, collection)));
    query.push_bind(crate::testing::parse_any(id).unwrap());
    query.build_query_scalar().fetch_one(&mut admin).await.unwrap()
}

async fn store(h: &Harness, collection: &str, column: &str, id: &str, bytes: Option<&[u8]>) {
    let mut admin = h.tdb.admin().await;
    let mut query = QueryBuilder::<Postgres>::new(format!("UPDATE {} SET \"{column}\" = ", table(h, collection)));
    query.push_bind(bytes.map(<[u8]>::to_vec));
    query.push(" WHERE id = ");
    query.push_bind(crate::testing::parse_any(id).unwrap());
    query.build().execute(&mut admin).await.unwrap();
}

/// `envelope` with its last byte, which is the tag's, changed.
fn altered_tag(mut envelope: Vec<u8>) -> Vec<u8> {
    let last = envelope.len() - 1;
    envelope[last] ^= 1;
    envelope
}

/// `envelope` with a byte of its key id changed: bytes 3 to 10, after the magic and version.
fn altered_kid(mut envelope: Vec<u8>) -> Vec<u8> {
    envelope[3] ^= 1;
    envelope
}

/// `value` sealed for `vault.note` of record `id` under a key outside the ring.
async fn sealed_by_a_stranger(h: &Harness, id: &str, value: &str) -> Vec<u8> {
    let mut tx =
        h.db.begin_tenant(&h.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let resolved = h.engine.resolve(&mut tx, "vault", Fresh::Registry).await.unwrap();
    drop(tx);
    let field = resolved.collection.field("note").unwrap();
    let slot = slot(
        h.scope.id().as_uuid(),
        &resolved.collection,
        crate::testing::parse_any(id).unwrap(),
        field,
    )
    .unwrap();
    // A key outside the directory: the envelope of a real DEK with its id changed.
    let keys = h.engine.field_keys().unwrap();
    keys.ensure_seal(
        core_protection::Owner::Tenant(h.scope.id().as_uuid()),
        core_protection::PURPOSE_FIELD,
    )
    .await
    .unwrap();
    altered_kid(keys.seal(&slot, &json!(value)).unwrap())
}

fn unavailable(resource: &Value) -> &Value {
    &resource["meta"]["unavailableFields"]
}

/// Every event of the test's thread as its fields, target included.
#[derive(Clone, Default)]
struct Lines(Arc<Mutex<Vec<String>>>);

impl<S: tracing::Subscriber> Layer<S> for Lines {
    fn on_event(&self, event: &tracing::Event<'_>, _: Context<'_, S>) {
        struct Fields(String);
        impl Visit for Fields {
            fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
                let _ = write!(self.0, " {}={value:?}", field.name());
            }
        }
        let mut fields = Fields(event.metadata().target().to_owned());
        event.record(&mut fields);
        self.0.lock().unwrap().push(fields.0);
    }
}

/// R3, C11: an altered tag, an altered key id and a key outside the ring each leave the value
/// out, on get, list, include and a write response, and name it in the resource's `meta`.
#[sqlx::test(migrations = false)]
async fn an_unreadable_value_is_left_out_and_named_in_meta(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    vault(&h).await;
    h.define(
        "shelves",
        None,
        json!([
            {"name": "label", "type": "STRING"},
            {"name": "item", "type": "LOOKUP", "reference": {"collection": "vault"}},
        ]),
        true,
    )
    .await;
    let id = entry(&h, "one").await;
    let shelf = h
        .create_document(
            "shelves",
            linked(json!({"label": "s"}), &[("item", "vault", Some(id.as_str()))]),
        )
        .await;
    let shelf = shelf["id"].as_str().unwrap().to_owned();
    let good = stored(&h, "vault", "note", &id).await.unwrap();
    let stranger = sealed_by_a_stranger(&h, &id, SENTINEL).await;
    for bad in [altered_tag(good.clone()), altered_kid(good.clone()), stranger] {
        store(&h, "vault", "note", &id, Some(&bad)).await;
        let expected = json!(["note"]);

        let (status, got) = h.call(Method::GET, &format!("vault/{id}"), None).await;
        assert_eq!(status, StatusCode::OK, "{got}");
        assert_eq!(unavailable(&got["data"]), &expected, "{got}");
        assert_eq!(got["data"]["attributes"]["note"], Value::Null, "{got}");
        assert_eq!(got["data"]["attributes"]["name"], json!("one"), "{got}");

        let (status, list) = h.call(Method::GET, "vault", None).await;
        assert_eq!(status, StatusCode::OK, "{list}");
        assert_eq!(unavailable(&list["data"][0]), &expected, "{list}");

        let (status, included) = h
            .call(Method::GET, &format!("shelves/{shelf}?include=item"), None)
            .await;
        assert_eq!(status, StatusCode::OK, "{included}");
        assert_eq!(unavailable(&included["included"][0]), &expected, "{included}");

        let (status, written) = h
            .call(
                Method::PATCH,
                &format!("vault/{id}"),
                Some(document(json!({"size": 6}))),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{written}");
        assert_eq!(unavailable(&written["data"]), &expected, "{written}");
        h.call(
            Method::PATCH,
            &format!("vault/{id}"),
            Some(document(json!({"size": 5}))),
        )
        .await;
    }
}

/// C11: one unreadable row leaves the rest of the page as it is.
#[sqlx::test(migrations = false)]
async fn one_unreadable_row_does_not_fail_the_page(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    vault(&h).await;
    let bad = entry(&h, "bad").await;
    let fine = entry(&h, "fine").await;
    let good = stored(&h, "vault", "note", &bad).await.unwrap();
    store(&h, "vault", "note", &bad, Some(&altered_tag(good))).await;
    let (status, list) = h.call(Method::GET, "vault", None).await;
    assert_eq!(status, StatusCode::OK, "{list}");
    let rows = list["data"].as_array().unwrap();
    assert_eq!(rows.len(), 2, "{list}");
    for row in rows {
        if row["id"] == json!(fine) {
            assert_eq!(row["attributes"]["note"], json!(SENTINEL), "{row}");
            assert!(row["meta"].get("unavailableFields").is_none(), "{row}");
        } else {
            assert_eq!(unavailable(row), &json!(["note"]), "{row}");
        }
    }
}

/// C11: a client that supplies a new value repairs the field without reading the old one.
#[sqlx::test(migrations = false)]
async fn a_write_overwrites_an_unreadable_value(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    vault(&h).await;
    let id = entry(&h, "one").await;
    let good = stored(&h, "vault", "note", &id).await.unwrap();
    store(&h, "vault", "note", &id, Some(&altered_tag(good))).await;
    let (status, body) = h
        .call(
            Method::PATCH,
            &format!("vault/{id}"),
            Some(document(json!({"note": "fresh"}))),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["attributes"]["note"], json!("fresh"), "{body}");
    assert!(body["data"]["meta"].get("unavailableFields").is_none(), "{body}");
}

/// R2: a decimal field reads back as its plain twin does. Its column is `bytea`, so the write binds
/// no `numeric`. (A `MONEY` field is
/// the next test.)
#[sqlx::test(migrations = false)]
async fn a_decimal_field_reads_back_as_its_plain_twin(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    h.define(
        "prices",
        None,
        json!([
            {"name": "label", "type": "STRING"},
            {"name": "amount", "type": "RATE", "encrypted": true},
            {"name": "plain_amount", "type": "RATE"},
            {"name": "rate", "type": "PERCENT", "encrypted": true},
            {"name": "plain_rate", "type": "PERCENT"},
        ]),
        true,
    )
    .await;
    let (status, body) = h
        .call(
            Method::POST,
            "prices",
            Some(document(json!({
                "label": "one",
                "amount": "19.99",
                "plain_amount": "19.99",
                "rate": "12.5", "plain_rate": "12.5",
            }))),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let id = body["data"]["id"].as_str().unwrap().to_owned();
    let (status, read) = h.call(Method::GET, &format!("prices/{id}"), None).await;
    assert_eq!(status, StatusCode::OK, "{read}");
    for reply in [&body, &read] {
        let served = &reply["data"]["attributes"];
        assert_eq!(served["amount"], served["plain_amount"], "{reply}");
        assert_eq!(served["rate"], served["plain_rate"], "{reply}");
    }
    assert!(stored(&h, "prices", "amount", &id).await.is_some());
}

/// Kn-dev spec p10/03 R38: an encrypted `MONEY` field seals its amount and currency as one
/// value, reads back as its plain twin, and has no filter, sort or aggregate.
#[sqlx::test(migrations = false)]
async fn an_encrypted_money_field_reads_back_as_its_plain_twin(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    h.define(
        "invoices",
        None,
        json!([
            {"name": "label", "type": "STRING"},
            {"name": "total", "type": "MONEY", "encrypted": true},
            {"name": "plain_total", "type": "MONEY"},
        ]),
        true,
    )
    .await;
    let value = json!({"amount": "19.99", "currency": "USD"});
    let (status, body) = h
        .call(
            Method::POST,
            "invoices",
            Some(document(json!({"label": "one", "total": value, "plain_total": value}))),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let id = body["data"]["id"].as_str().unwrap().to_owned();
    let (status, read) = h.call(Method::GET, &format!("invoices/{id}"), None).await;
    assert_eq!(status, StatusCode::OK, "{read}");
    for reply in [&body, &read] {
        let served = &reply["data"]["attributes"];
        assert_eq!(served["total"], served["plain_total"], "{reply}");
        assert_eq!(served["total"], value, "{reply}");
    }
    let sealed = stored(&h, "invoices", "total", &id).await.unwrap();
    assert!(
        !sealed.windows(5).any(|window| window == b"19.99"),
        "the amount is not in the column"
    );
    let (status, body) = h
        .call(
            Method::GET,
            "invoices?filter[total.amount][gt]=1&filter[total.currency][eq]=USD",
            None,
        )
        .await;
    assert_ne!(status, StatusCode::OK, "no filter on a protected field: {body}");
    h.stop().await;
}

/// C11: a value that does not open never holds its record in place.
#[sqlx::test(migrations = false)]
async fn a_record_with_an_unreadable_value_deletes(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    vault(&h).await;
    let id = entry(&h, "one").await;
    let good = stored(&h, "vault", "note", &id).await.unwrap();
    store(&h, "vault", "note", &id, Some(&altered_tag(good))).await;
    let (status, body) = h.call(Method::DELETE, &format!("vault/{id}"), None).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    assert_eq!(h.count("vault").await, 0);
}

/// C11: `meta` names only what the caller would have been served.
#[sqlx::test(migrations = false)]
async fn an_unserved_or_sparse_excluded_field_is_not_named(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    vault(&h).await;
    let id = entry(&h, "one").await;
    for column in ["note", "token"] {
        let good = stored(&h, "vault", column, &id).await.unwrap();
        store(&h, "vault", column, &id, Some(&altered_tag(good))).await;
    }
    let (_, sparse) = h
        .call(Method::GET, &format!("vault/{id}?fields[vault]=name"), None)
        .await;
    assert!(sparse["data"]["meta"].get("unavailableFields").is_none(), "{sparse}");
    let (_, full) = h.call(Method::GET, &format!("vault/{id}"), None).await;
    assert_eq!(
        unavailable(&full["data"]),
        &json!(["note"]),
        "a secret is never served: {full}"
    );
    h.rules
        .lock()
        .unwrap()
        .fields
        .insert("vault".to_owned(), ["name".to_owned()].into_iter().collect());
    let (_, hidden) = h.call(Method::GET, &format!("vault/{id}"), None).await;
    assert!(hidden["data"]["meta"].get("unavailableFields").is_none(), "{hidden}");
}

/// R3: each failed open logs its reason beside the counter (`count_failure` writes both, and
/// the SDK build here has no metric reader), and never the value.
#[sqlx::test(migrations = false)]
async fn each_failed_open_counts_its_reason(pool: PgPoolOptions, connect: PgConnectOptions) {
    let lines = Lines::default();
    // `sqlx::test` runs on a current-thread runtime: the process's tasks run on this thread.
    let _guard = tracing::subscriber::set_default(tracing_subscriber::registry().with(lines.clone()));
    let h = Harness::new(pool, connect).await;
    vault(&h).await;
    let id = entry(&h, "one").await;
    let good = stored(&h, "vault", "note", &id).await.unwrap();
    let cases: [(&[u8], &str); 3] = [
        (&altered_tag(good.clone()), "tag"),
        (&altered_kid(good.clone()), "unknown-key"),
        (b"KF", "malformed"),
    ];
    for (bytes, reason) in cases {
        lines.0.lock().unwrap().clear();
        store(&h, "vault", "note", &id, Some(bytes)).await;
        h.call(Method::GET, &format!("vault/{id}"), None).await;
        let lines = lines.0.lock().unwrap();
        let failed: Vec<&String> = lines.iter().filter(|line| line.contains("did not open")).collect();
        assert_eq!(failed.len(), 1, "{lines:?}");
        assert!(failed[0].contains(&format!("reason=\"{reason}\"")), "{failed:?}");
    }
}

/// R3: a value too large to seal fails the write, which leaves no row and names no value. It
/// goes to the engine directly: the body limit answers first on the routes.
#[sqlx::test(migrations = false)]
async fn a_failed_seal_commits_nothing(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    h.define(
        "blobs",
        None,
        json!([{"name": "body", "type": "JSON", "encrypted": true}]),
        true,
    )
    .await;
    let actor = h.actor();
    let request = Request::testing(&actor, None, None);
    let mut tx =
        h.db.begin_tenant(&h.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let resolved = h.engine.resolve(&mut tx, "blobs", Fresh::Registry).await.unwrap();
    let huge = "x".repeat(17 * 1024 * 1024);
    let refused = h
        .engine
        .create(
            &mut tx,
            &request,
            &resolved.collection,
            record(json!({"body": {"text": huge}})),
        )
        .await;
    let Err(error) = refused else {
        panic!("a value past the envelope limit was sealed");
    };
    assert!(!error.to_string().contains("xxxx"), "the error names no value");
    drop(tx);
    assert_eq!(h.count("blobs").await, 0);
}

/// R18: a ciphertext moved by SQL to another record, field or tenant does not open.
#[sqlx::test(migrations = false)]
async fn a_ciphertext_copied_to_another_record_field_or_tenant_does_not_open(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let h = Harness::new(pool, connect).await;
    vault(&h).await;
    let source = entry(&h, "source").await;
    let target = entry(&h, "target").await;
    let note = stored(&h, "vault", "note", &source).await.unwrap();

    store(&h, "vault", "note", &target, Some(&note)).await;
    let (_, moved) = h.call(Method::GET, &format!("vault/{target}"), None).await;
    assert_eq!(unavailable(&moved["data"]), &json!(["note"]), "another record: {moved}");

    let (_, source_doc) = h.call(Method::GET, &format!("vault/{source}"), None).await;
    assert!(source_doc["data"]["meta"].get("unavailableFields").is_none());
    let token = stored(&h, "vault", "token", &source).await.unwrap();
    store(&h, "vault", "note", &source, Some(&token)).await;
    let (_, swapped) = h.call(Method::GET, &format!("vault/{source}"), None).await;
    assert_eq!(
        unavailable(&swapped["data"]),
        &json!(["note"]),
        "another field: {swapped}"
    );

    // Another tenant's slot differs in its tenant id and derives another key.
    let (other, _) = h.other_tenant("tenant-b").await;
    let mut tx =
        h.db.begin_tenant(&h.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let resolved = h.engine.resolve(&mut tx, "vault", Fresh::Registry).await.unwrap();
    drop(tx);
    let field = resolved.collection.field("note").unwrap();
    let id = crate::testing::parse_any(&source).unwrap();
    let keys = h.engine.field_keys().unwrap();
    keys.ensure_seal(
        core_protection::Owner::Tenant(other.id().as_uuid()),
        core_protection::PURPOSE_FIELD,
    )
    .await
    .unwrap();
    let theirs = slot(other.id().as_uuid(), &resolved.collection, id, field).unwrap();
    let foreign = keys.seal(&theirs, &json!(SENTINEL)).unwrap();
    store(&h, "vault", "note", &source, Some(&foreign)).await;
    let (_, crossed) = h.call(Method::GET, &format!("vault/{source}"), None).await;
    assert_eq!(
        unavailable(&crossed["data"]),
        &json!(["note"]),
        "another tenant: {crossed}"
    );
}

/// R3, R7: the plaintext is in no table row, outbox row or history snapshot.
#[sqlx::test(migrations = false)]
async fn the_table_and_outbox_rows_hold_no_plaintext(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    vault(&h).await;
    let id = entry(&h, "one").await;
    let (status, body) = h
        .call(
            Method::PATCH,
            &format!("vault/{id}"),
            Some(document(json!({"note": format!("{SENTINEL}-2"), "size": 9}))),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    h.call(Method::DELETE, &format!("vault/{id}"), None).await;
    let mut admin = h.tdb.admin().await;
    let tenant = h.scope.id().as_uuid();
    let payloads: Vec<Vec<u8>> = sqlx::query_scalar("SELECT payload FROM outbox WHERE tenant_id = $1")
        .bind(tenant)
        .fetch_all(&mut admin)
        .await
        .unwrap();
    assert!(!payloads.is_empty());
    for payload in payloads {
        assert!(!String::from_utf8_lossy(&payload).contains(SENTINEL));
    }
    let snapshots: Vec<String> =
        sqlx::query_scalar("SELECT snapshot::text || changed_fields::text FROM record_version WHERE tenant_id = $1")
            .bind(tenant)
            .fetch_all(&mut admin)
            .await
            .unwrap();
    assert!(snapshots.iter().all(|row| !row.contains(SENTINEL)));
}

#[sqlx::test(migrations = false)]
async fn the_stored_column_is_an_envelope(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    vault(&h).await;
    let id = entry(&h, "one").await;
    let note = stored(&h, "vault", "note", &id).await.unwrap();
    assert_eq!(&note[..2], b"KF");
    assert!(!String::from_utf8_lossy(&note).contains(SENTINEL));
}

/// R6: an included resource is projected as a primary one: its encrypted value opens, its
/// secret is absent.
#[sqlx::test(migrations = false)]
async fn included_resources_project_protected_fields(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    vault(&h).await;
    h.define(
        "shelves",
        None,
        json!([{"name": "item", "type": "LOOKUP", "reference": {"collection": "vault"}}]),
        true,
    )
    .await;
    let id = entry(&h, "one").await;
    let shelf = h
        .create_document("shelves", linked(json!({}), &[("item", "vault", Some(id.as_str()))]))
        .await;
    let (status, body) = h
        .call(
            Method::GET,
            &format!("shelves/{}?include=item", shelf["id"].as_str().unwrap()),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let attributes = &body["included"][0]["attributes"];
    assert_eq!(attributes["note"], json!(SENTINEL), "{body}");
    assert!(attributes.get("token").is_none(), "{body}");
}

/// R6: a write response is read under the caller's read scope, so a row-scoped reader who may
/// write a row it cannot read gets nothing of it.
#[sqlx::test(migrations = false)]
async fn a_row_scoped_reader_gets_no_encrypted_value_from_a_write_response(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let h = Harness::new(pool, connect).await;
    vault(&h).await;
    let id = entry(&h, "one").await;
    h.narrow("vault", 100);
    let (status, body) = h
        .call(
            Method::PATCH,
            &format!("vault/{id}"),
            Some(document(json!({"name": "two"}))),
        )
        .await;
    assert!(!body.to_string().contains(SENTINEL), "{status}: {body}");
}

/// R11, C4: `null` clears a secret that is not required, and is refused on one that is.
#[sqlx::test(migrations = false)]
async fn a_secret_clears_with_null_unless_required(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    h.define(
        "pairs",
        None,
        json!([
            {"name": "free", "type": "STRING", "classification": "secret"},
            {"name": "must", "type": "STRING", "classification": "secret", "required": true,
             "erasureAction": "replace", "erasureReplacement": "erased-{id}"},
        ]),
        true,
    )
    .await;
    let created = h.create("pairs", json!({"free": SENTINEL, "must": SENTINEL})).await;
    let id = created["id"].as_str().unwrap();
    let path = format!("pairs/{id}");
    let (status, body) = h
        .call(Method::PATCH, &path, Some(document(json!({"free": null}))))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(stored(&h, "pairs", "free", id).await, None);
    let (status, body) = h
        .call(Method::PATCH, &path, Some(document(json!({"must": null}))))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(stored(&h, "pairs", "must", id).await.is_some());
}

/// R12: an edit that does not supply a secret leaves its bytes as they are.
#[sqlx::test(migrations = false)]
async fn an_omitted_secret_keeps_its_ciphertext_bytes(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    vault(&h).await;
    let id = entry(&h, "one").await;
    let before = stored(&h, "vault", "token", &id).await;
    let (status, body) = h
        .call(
            Method::PATCH,
            &format!("vault/{id}"),
            Some(document(json!({"size": 7}))),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(stored(&h, "vault", "token", &id).await, before);
}

/// R16: a formula reads an encrypted input.
#[sqlx::test(migrations = false)]
async fn a_formula_reads_an_encrypted_input(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    h.define(
        "payslips",
        None,
        json!([
            {"name": "gross", "type": "DOUBLE", "encrypted": true},
            {"name": "twice", "type": "FORMULA", "formula": {"expression": "gross * 2", "returnType": "NUMBER"}},
        ]),
        true,
    )
    .await;
    let created = h.create("payslips", json!({"gross": 21})).await;
    assert_eq!(created["attributes"]["twice"], json!(42), "{created}");
    let id = created["id"].as_str().unwrap();
    let (_, got) = h.call(Method::GET, &format!("payslips/{id}"), None).await;
    assert_eq!(got["data"]["attributes"]["twice"], json!(42), "{got}");
    assert!(got["data"]["meta"].get("unavailableFields").is_none(), "{got}");
}

/// R5: no line of any target holds a supplied value, on a write that succeeds and on one a
/// stage refuses.
#[sqlx::test(migrations = false)]
async fn log_capture_holds_no_sentinel(pool: PgPoolOptions, connect: PgConnectOptions) {
    let lines = Lines::default();
    let _guard = tracing::subscriber::set_default(tracing_subscriber::registry().with(lines.clone()));
    let h = Harness::new(pool, connect).await;
    vault(&h).await;
    let id = entry(&h, "one").await;
    h.call(Method::GET, &format!("vault/{id}"), None).await;
    h.call(
        Method::PATCH,
        &format!("vault/{id}"),
        Some(document(json!({"size": "not a number", "note": SENTINEL}))),
    )
    .await;
    h.call(Method::DELETE, &format!("vault/{id}"), None).await;
    let lines = lines.0.lock().unwrap();
    assert!(!lines.is_empty());
    assert!(lines.iter().all(|line| !line.contains(SENTINEL)), "{lines:?}");
}

/// Spec p2/21 R7: a generic pipeline write naming a protected field in its body never reaches
/// the store, on create and on update: the split comes first, so such a body is a code defect.
#[sqlx::test(migrations = false)]
async fn a_body_naming_a_protected_field_is_internal(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    vault(&h).await;
    let id = entry(&h, "one").await;
    let actor = h.actor();
    let request = Request::testing(&actor, None, None);
    let mut tx =
        h.db.begin_tenant(&h.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let vault = h
        .engine
        .resolve(&mut tx, "vault", Fresh::Registry)
        .await
        .unwrap()
        .collection;
    let body = record(json!({"name": "x", "note": SENTINEL}));
    let created = h
        .pipeline
        .create(&mut Tx::Tenant(&mut tx), &request, &vault, body.clone())
        .await;
    let updated = h
        .pipeline
        .update(
            &mut Tx::Tenant(&mut tx),
            &request,
            &vault,
            crate::testing::parse_any(&id).unwrap(),
            body,
        )
        .await;
    for result in [created, updated] {
        let Err(core_metadata::WriteError::Internal(message)) = result else {
            panic!("a body naming a protected field was written");
        };
        assert!(!message.contains(SENTINEL), "{message}");
    }
}

/// `changedFields` of each `UPDATED` record event of `vault`, in order.
async fn updates(h: &Harness) -> Vec<Value> {
    let mut admin = h.tdb.admin().await;
    let rows: Vec<Vec<u8>> = sqlx::query_scalar(
        "SELECT payload FROM outbox WHERE tenant_id = $1 AND kind LIKE 'kelta.record.changed.%' ORDER BY created_at, seq",
    )
    .bind(h.scope.id().as_uuid())
    .fetch_all(&mut admin)
    .await
    .unwrap();
    rows.iter()
        .map(|row| serde_json::from_slice::<Value>(row).unwrap())
        .filter(|event| event["payload"]["collectionName"] == "vault" && event["payload"]["changeType"] == "UPDATED")
        .map(|event| event["payload"]["changedFields"].clone())
        .collect()
}

/// Spec p2/21 R7: an update of only protected fields still emits its event, naming them.
#[sqlx::test(migrations = false)]
async fn a_protected_only_update_emits_one_event(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    vault(&h).await;
    let id = entry(&h, "one").await;
    let (status, body) = h
        .call(
            Method::PATCH,
            &format!("vault/{id}"),
            Some(document(json!({"token": "new"}))),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(updates(&h).await, [json!(["token"])]);
}

/// Spec p2/21 R7, R11: an identical resend counts as a write, so an update is no equality oracle.
#[sqlx::test(migrations = false)]
async fn an_identical_resend_emits_an_event(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    vault(&h).await;
    let id = entry(&h, "one").await;
    let before = stored(&h, "vault", "token", &id).await;
    let (status, body) = h
        .call(
            Method::PATCH,
            &format!("vault/{id}"),
            Some(document(json!({"token": SENTINEL}))),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(updates(&h).await, [json!(["token"])]);
    assert_ne!(stored(&h, "vault", "token", &id).await, before, "a fresh nonce");
}

/// Spec p2/21 R7: the record a write hands on, to hooks and to the response, holds no protected
/// value: the split takes it before the first clone.
#[sqlx::test(migrations = false)]
async fn sent_and_hooks_never_see_a_protected_value(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    vault(&h).await;
    let actor = h.actor();
    let request = Request::testing(&actor, None, None);
    let mut tx =
        h.db.begin_tenant(&h.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let vault = h
        .engine
        .resolve(&mut tx, "vault", Fresh::Registry)
        .await
        .unwrap()
        .collection;
    let written = h
        .engine
        .create(
            &mut tx,
            &request,
            &vault,
            record(json!({"name": "a", "note": SENTINEL, "token": SENTINEL})),
        )
        .await
        .unwrap();
    assert!(!format!("{:?}", written.record).contains(SENTINEL));
    drop(tx);
}

/// Spec p2/21 R16: an input that does not open suppresses its formula, value and diagnostic, and
/// the resource's `meta` names the formula's source.
#[sqlx::test(migrations = false)]
async fn a_failed_open_suppresses_a_dependent_formula_and_merges_meta(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    h.define(
        "payslips",
        None,
        json!([
            {"name": "gross", "type": "DOUBLE", "encrypted": true},
            {"name": "twice", "type": "FORMULA", "formula": {"expression": "gross * 2", "returnType": "NUMBER"}},
        ]),
        true,
    )
    .await;
    let created = h.create("payslips", json!({"gross": 21})).await;
    let id = created["id"].as_str().unwrap();
    let good = stored(&h, "payslips", "gross", id).await.unwrap();
    store(&h, "payslips", "gross", id, Some(&altered_tag(good))).await;
    let (status, got) = h.call(Method::GET, &format!("payslips/{id}"), None).await;
    assert_eq!(status, StatusCode::OK, "{got}");
    assert_eq!(got["data"]["attributes"]["twice"], Value::Null, "{got}");
    assert!(
        unavailable(&got["data"]).as_array().unwrap().contains(&json!("gross")),
        "{got}"
    );
    assert!(got["data"]["meta"].get("formulaErrors").is_none(), "{got}");
}

/// Spec p2/21 R13: the wizard refuses a display field that is encrypted, and defines nothing.
#[sqlx::test(migrations = false)]
async fn the_wizard_refuses_a_protected_display_field(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let actor = h.actor();
    let request = Request::testing(&actor, None, None);
    let body = json!({"data": {"type": define::RESOURCE_TYPE, "attributes": {
        "idPrefix": crate::testing::test_prefix("logs"), "name": "logs", "displayName": "Logs", "displayField": "pin",
        "fields": [{"name": "pin", "type": "STRING", "encrypted": true}],
    }}});
    let mut tx =
        h.db.begin_tenant(&h.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let refused = define::define(&h.pipeline, &mut Tx::Tenant(&mut tx), &request, &body).await;
    assert!(refused.is_err(), "an encrypted field became the display field");
}
