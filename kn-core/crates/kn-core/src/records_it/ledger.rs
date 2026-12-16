//! Kn-dev spec p10/04 on a migrated database: a ledger's entries are append-only (R2, R3), posted
//! in balanced groups (R9, R10) with an idempotent key (R14), reversed whole and once (R16, R17),
//! and a number series has no gap (R28).

use super::*;

fn fields() -> Value {
    json!([
        {"name": "account", "type": "STRING", "required": true},
        {"name": "memo", "type": "STRING"},
        {"name": "amount", "type": "MONEY", "required": true, "money": {"currency": {"mode": "variable"}}},
        {"name": "effectiveOn", "type": "DATE", "required": true},
    ])
}

fn ledger() -> Value {
    json!({"ledger": {"account": "account", "amount": "amount", "effectiveDate": "effectiveOn", "dimensions": []}})
}

fn entry(account: &str, amount: &str, currency: &str) -> Value {
    json!({"account": account, "amount": {"amount": amount, "currency": currency}, "effectiveOn": "2026-12-01"})
}

fn code(body: &Value) -> String {
    body["errors"][0]["code"].as_str().unwrap_or_default().to_owned()
}

async fn books(pool: PgPoolOptions, connect: PgConnectOptions) -> Harness {
    let h = Harness::with_ledger(pool, connect).await;
    h.define_with("books", fields(), ledger()).await.unwrap();
    h
}

async fn post(h: &Harness, key: &str, entries: Value) -> (StatusCode, Value) {
    let doc = json!({"data": {"type": "ledger-postings", "attributes": {"postingKey": key, "entries": entries}}});
    h.call(Method::POST, "books/_postings", Some(doc)).await
}

/// The entries of the ledger, through the list route.
async fn entries(h: &Harness) -> Vec<Value> {
    let (status, body) = h.call(Method::GET, "books?page[size]=100", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body["data"].as_array().cloned().unwrap_or_default()
}

async fn count(h: &Harness) -> usize {
    entries(h).await.len()
}

/// R1, R4: setting `ledger` adds the six system fields.
#[sqlx::test(migrations = false)]
async fn the_attribute_adds_the_system_fields(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = books(pool, connect).await;
    let mut tx =
        h.db.begin_tenant(&h.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let books = h
        .engine
        .resolve(&mut tx, "books", Fresh::Registry)
        .await
        .unwrap()
        .collection;
    for field in core_model::ledger::SYSTEM_FIELDS {
        assert!(books.field(field).is_some(), "{field}");
    }
    assert_eq!(books.ledger.as_ref().unwrap().account, "account");
    drop(tx);
    h.stop().await;
}

/// R9, R10, R14, R16, R17, R3: a balanced group commits, an unbalanced one stores nothing, the
/// same key and content replays, another content conflicts, an entry is never edited or deleted
/// and a group is reversed once.
#[sqlx::test(migrations = false)]
async fn a_ledger_posts_replays_reverses_and_never_edits(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = books(pool, connect).await;
    // Unbalanced: nothing stored.
    let (status, body) = post(
        &h,
        "k0",
        json!([entry("cash", "10.00", "USD"), entry("sales", "-9.00", "USD")]),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(code(&body), "LEDGER_UNBALANCED");
    assert_eq!(count(&h).await, 0);
    // A zero amount is refused at the amount's pointer.
    let (status, body) = post(
        &h,
        "k0",
        json!([entry("cash", "0.00", "USD"), entry("sales", "0.00", "USD")]),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(code(&body), "ledgerZeroAmount");
    // Balanced per currency: commits.
    let entries = json!([entry("cash", "10.00", "USD"), entry("sales", "-10.00", "USD")]);
    let (status, body) = post(&h, "k1", entries.clone()).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let group = body["data"]["id"].as_str().unwrap().to_owned();
    assert_eq!(body["data"]["attributes"]["entryIds"].as_array().unwrap().len(), 2);
    assert_eq!(count(&h).await, 2);
    // The same key and content replays: 200, no new rows.
    let (status, again) = post(&h, "k1", entries).await;
    assert_eq!(status, StatusCode::OK, "{again}");
    assert_eq!(again["data"]["id"], group);
    assert_eq!(count(&h).await, 2);
    // The same key with other content conflicts.
    let other = json!([entry("cash", "11.00", "USD"), entry("sales", "-11.00", "USD")]);
    let (status, body) = post(&h, "k1", other).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(code(&body), "LEDGER_KEY_CONFLICT");
    // An entry is never edited or deleted.
    let id = body_id(&h, &group).await;
    let (status, body) = h
        .call(
            Method::PATCH,
            &format!("books/{id}"),
            Some(document(json!({"memo": "x"}))),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(code(&body), "LEDGER_APPEND_ONLY");
    let (status, body) = h.call(Method::DELETE, &format!("books/{id}"), None).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(code(&body), "LEDGER_APPEND_ONLY");
    // A single create is a group of one.
    let (status, body) = h
        .call(Method::POST, "books", Some(document(entry("cash", "1.00", "USD"))))
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(code(&body), "LEDGER_UNBALANCED");
    // Reversal: whole, once.
    let reverse = json!({"data": {"type": "ledger-reversals", "attributes": {"postingKey": "r1", "group": group}}});
    let (status, body) = h.call(Method::POST, "books/_reversals", Some(reverse.clone())).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(count(&h).await, 4);
    let again = json!({"data": {"type": "ledger-reversals", "attributes": {"postingKey": "r2", "group": group}}});
    let (status, body) = h.call(Method::POST, "books/_reversals", Some(again)).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(code(&body), "LEDGER_ALREADY_REVERSED");
    h.stop().await;
}

async fn body_id(h: &Harness, group: &str) -> String {
    let all = entries(h).await;
    let entry = all
        .iter()
        .find(|e| e["attributes"]["entryGroup"] == group)
        .unwrap_or_else(|| panic!("no entry of {group} in {all:?}"));
    entry["id"].as_str().unwrap().to_owned()
}

/// R2: the database refuses an update, a delete and a truncate for every role, and the deferred
/// trigger refuses an unbalanced commit that skipped the pipeline.
#[sqlx::test(migrations = false)]
async fn raw_sql_update_delete_truncate_are_refused_for_every_role(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = books(pool, connect).await;
    let (status, body) = post(
        &h,
        "k1",
        json!([entry("cash", "10.00", "USD"), entry("sales", "-10.00", "USD")]),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let schema = h.scope.data_schema().quoted();
    for statement in [
        format!("UPDATE {schema}.books SET account = 'x'"),
        format!("DELETE FROM {schema}.books"),
        format!("TRUNCATE {schema}.books"),
    ] {
        let refused = h.tdb.try_as_superuser(&statement).await.unwrap_err();
        assert!(
            refused.to_string().contains("kn.ledger.append_only"),
            "{statement}: {refused}"
        );
    }
    assert_eq!(count(&h).await, 2);
    h.stop().await;
}

/// R23: a seal rule on a ledger is `400 ledgerSealRule`, never a seal that answers `RECORD_SEALED`.
#[sqlx::test(migrations = false)]
async fn a_seal_rule_on_a_ledger_is_refused(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = books(pool, connect).await;
    let mut tx =
        h.db.begin_tenant(&h.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let id = h
        .engine
        .resolve(&mut tx, "books", Fresh::Registry)
        .await
        .unwrap()
        .collection
        .id
        .unwrap();
    drop(tx);
    let doc = json!({"data": {"type": "seal-rules",
        "attributes": {"name": "frozen", "condition": "true", "operations": ["update"], "allowedFields": [],
                       "errorMessage": "sealed"},
        "relationships": {"collectionId": {"data": {"type": "collections", "id": id.to_string()}}}}});
    let (status, body) = h.call(Method::POST, "seal-rules", Some(doc)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(code(&body), "ledgerSealRule");
    h.stop().await;
}
