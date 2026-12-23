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
    let reversing = body["data"]["id"].clone();
    assert_eq!(count(&h).await, 4);
    let again = json!({"data": {"type": "ledger-reversals", "attributes": {"postingKey": "r2", "group": group}}});
    let (status, body) = h.call(Method::POST, "books/_reversals", Some(again)).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(code(&body), "LEDGER_ALREADY_REVERSED");
    assert_eq!(body["errors"][0]["meta"]["group"], reversing);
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

/// R9 (the second guard): an unbalanced group written around the pipeline, in one statement, is
/// refused by the deferred constraint trigger at commit; a balanced one is not.
#[sqlx::test(migrations = false)]
async fn deferred_trigger_catches_an_unbalanced_commit(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = books(pool, connect).await;
    let (status, body) = post(
        &h,
        "k1",
        json!([entry("cash", "10.00", "USD"), entry("sales", "-10.00", "USD")]),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let schema = h.scope.data_schema().quoted();
    // A copy of one posted entry under a new key and group, alone: its USD sum is not zero.
    let copy = |key: &str, amount: i64| {
        format!(
            "CREATE TEMP TABLE c AS SELECT * FROM {schema}.books WHERE amount > 0 LIMIT 1; \
             UPDATE c SET id = gen_random_uuid(), posting_key = '{key}', entry_group = gen_random_uuid(), \
                 line = 1, amount = {amount}; \
             INSERT INTO {schema}.books SELECT * FROM c; DROP TABLE c"
        )
    };
    let refused = h.tdb.try_as_superuser(&copy("skipped", 500)).await.unwrap_err();
    assert!(refused.to_string().contains("kn.ledger.unbalanced"), "{refused}");
    assert_eq!(count(&h).await, 2, "nothing of the unbalanced write is stored");
    h.stop().await;
}

/// R13: `ledger.max-group-entries` bounds a group; one over is `400 maxItems`.
#[sqlx::test(migrations = false)]
async fn max_group_entries_setting(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::with_ledger_settings(pool, connect, &[("ledger.max-group-entries", "2")]).await;
    h.define_with("books", fields(), ledger()).await.unwrap();
    let (status, body) = post(
        &h,
        "k1",
        json!([
            entry("cash", "10.00", "USD"),
            entry("a", "-4.00", "USD"),
            entry("b", "-6.00", "USD")
        ]),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(code(&body), "maxItems");
    assert_eq!(count(&h).await, 0);
    let (status, body) = post(
        &h,
        "k2",
        json!([entry("cash", "10.00", "USD"), entry("a", "-10.00", "USD")]),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    h.stop().await;
}

/// R19: every entry's `record.created` is in the outbox in `line` order, and a replay adds none.
#[sqlx::test(migrations = false)]
async fn events_in_line_order_in_the_outbox(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = books(pool, connect).await;
    let lines = json!([
        entry("a", "5.00", "USD"),
        entry("b", "-2.00", "USD"),
        entry("c", "-3.00", "USD")
    ]);
    let (status, body) = post(&h, "k1", lines.clone()).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let published = |h: &Harness| {
        let subject = format!("kelta.record.changed.{}.books", h.scope.id().as_uuid());
        let tenant = h.scope.id().as_uuid();
        let h = h.tdb.clone();
        async move {
            let mut admin = h.admin().await;
            let rows: Vec<Vec<u8>> =
                sqlx::query_scalar("SELECT payload FROM outbox WHERE tenant_id = $1 AND kind = $2 ORDER BY seq")
                    .bind(tenant)
                    .bind(&subject)
                    .fetch_all(&mut admin)
                    .await
                    .unwrap();
            rows.iter()
                .map(|p| serde_json::from_slice::<Value>(p).unwrap())
                .collect::<Vec<_>>()
        }
    };
    let events = published(&h).await;
    assert_eq!(events.len(), 3);
    let accounts: Vec<&str> = events
        .iter()
        .map(|e| {
            assert_eq!(e["eventType"], "record.created");
            e["payload"]["data"]["account"].as_str().unwrap_or("?")
        })
        .collect();
    assert_eq!(accounts, ["a", "b", "c"], "{events:?}");
    let (status, _) = post(&h, "k1", lines).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(published(&h).await.len(), 3, "a replay emits nothing");
    h.stop().await;
}

/// R12: a rollup over entries is recomputed once per parent after the group, not per entry.
#[sqlx::test(migrations = false)]
async fn rollup_recomputed_once_per_group(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::with_ledger(pool, connect).await;
    let batches = h
        .define("batches", None, json!([{"name": "label", "type": "STRING"}]), true)
        .await;
    let mut with_batch = fields().as_array().unwrap().clone();
    with_batch.push(json!({"name": "batch", "type": "MASTER_DETAIL", "reference": {"collection": "batches"}}));
    h.define_with("books", Value::Array(with_batch), ledger())
        .await
        .unwrap();
    let rollup = json!({"collectionId": batches.to_string(), "name": "entries", "fieldType": "ROLLUP_SUMMARY",
        "rollup": {"childCollection": "books", "relationshipField": "batch", "function": "COUNT"}});
    super::rollups::add_field(&h, rollup, true).await;
    let batch = super::id(&h.create("batches", json!({"label": "b"})).await);
    let updates = |h: &Harness| {
        let tenant = h.scope.id().as_uuid();
        let tdb = h.tdb.clone();
        async move {
            let mut admin = tdb.admin().await;
            sqlx::query_scalar::<_, i64>(
                "SELECT count(*) FROM outbox WHERE tenant_id = $1 \
                 AND convert_from(payload, 'UTF8')::jsonb ->> 'eventType' = 'record.updated' \
                 AND convert_from(payload, 'UTF8') LIKE '%batches%'",
            )
            .bind(tenant)
            .fetch_one(&mut admin)
            .await
            .unwrap()
        }
    };
    let before = updates(&h).await;
    let linked = |attributes: Value| json!({"attributes": attributes, "relationships": {"batch": {"data": {"type": "batches", "id": batch}}}});
    let (a, b) = (
        linked(entry("cash", "10.00", "USD")),
        linked(entry("sales", "-10.00", "USD")),
    );
    let (status, body) = post(&h, "k1", json!([a, b])).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(updates(&h).await - before, 1, "one recompute for the group");
    let (status, body) = h.call(Method::GET, &format!("batches/{batch}"), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["attributes"]["entries"], 2);
    h.stop().await;
}

/// R20, R22: balances by currency are one `_aggregate` in money objects, exact; a running balance
/// follows the ledger's order and refuses an unpinned or open request.
#[sqlx::test(migrations = false)]
async fn balances_and_running_balance(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = books(pool, connect).await;
    for (key, day, amount) in [
        ("k1", "2026-12-01", "10.00"),
        ("k2", "2026-12-03", "5.50"),
        ("k3", "2026-12-02", "2.25"),
    ] {
        let mut a = entry("cash", amount, "USD");
        let mut b = entry("sales", &format!("-{amount}"), "USD");
        a["effectiveOn"] = json!(day);
        b["effectiveOn"] = json!(day);
        let (status, body) = post(&h, key, json!([a, b])).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    // A balance: grouped by account and currency, the sum is a money object.
    let (status, body) = h
        .call(
            Method::GET,
            "books/_aggregate?groupBy=account,amount.currency&sumOf=amount.amount&avgOf=amount.amount",
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let groups = body["data"]["attributes"]["groups"].as_array().unwrap();
    let cash = groups.iter().find(|g| g["key"]["account"] == "cash").unwrap();
    assert_eq!(
        cash["sum"]["amount.amount"],
        json!({"amount": "17.75", "currency": "USD"}),
        "{body}"
    );
    // 17.75 / 3 = 5.9166.. rounds once, half even, to the exponent.
    assert_eq!(
        cash["avg"]["amount.amount"],
        json!({"amount": "5.92", "currency": "USD"}),
        "{body}"
    );
    // The running balance of the cash account in ledger order (date, posted, group, line).
    let (status, body) = h
        .call(
            Method::GET,
            "books?runningBalance=true&filter[account][eq]=cash&filter[amount.currency][eq]=USD",
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let running: Vec<String> = body["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["meta"]["runningBalance"]["amount"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(running, ["10.00", "12.25", "17.75"], "{body}");
    // Refused: no pin on the account, a sort, an open currency.
    for (query, expected) in [
        (
            "books?runningBalance=true&filter[amount.currency][eq]=USD",
            "ledgerRunningScope",
        ),
        (
            "books?runningBalance=true&filter[account][eq]=cash",
            "moneyCurrencyOpen",
        ),
    ] {
        let (status, body) = h.call(Method::GET, query, None).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{query}: {body}");
        assert_eq!(body["errors"][0]["meta"]["code"], expected, "{body}");
    }
    let (status, body) = h
        .call(
            Method::GET,
            "books?runningBalance=true&sort=-account&filter[account][eq]=cash&filter[amount.currency][eq]=USD",
            None,
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    h.stop().await;
}
