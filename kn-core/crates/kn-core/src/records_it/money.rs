//! Kn-dev spec p10/03 on a migrated database: the tenant's own currencies (R10, R12), the exponent
//! checks that read them (R6), the money wire form (R4, R5) and the `fx-rates` range key (R13).

use super::*;

fn gadgets_fields() -> Value {
    json!([
        {"name": "name", "type": "STRING", "required": true},
        {"name": "price", "type": "MONEY"},
        {"name": "fee", "type": "MONEY", "money": {"currency": {"mode": "fixed", "code": "JPY"}, "min": 0}},
    ])
}

fn code(body: &Value) -> String {
    body["errors"][0]["code"].as_str().unwrap_or_default().to_owned()
}

/// A currency row written through the pipeline and echoed, so the registry reloads (rule 3).
async fn add_currency(h: &Harness, row: Value) {
    let actor = h.actor();
    let request = Request::testing(&actor, None, None);
    let collection = h.pipeline.registry().get("currencies").unwrap();
    let mut tx =
        h.db.begin_tenant(&h.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let written = h
        .pipeline
        .create(&mut Tx::Tenant(&mut tx), &request, collection, record(row))
        .await
        .unwrap();
    h.commit(tx, written.pending, true).await;
}

/// R10, R12: a currency a tenant adds is valid from the next write, with the exponent it gave.
#[sqlx::test(migrations = false)]
async fn a_tenant_added_currency_is_read_with_its_own_exponent(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    h.define("gadgets", Some("name"), gadgets_fields(), true).await;
    let points = json!({"name": "a", "price": {"amount": "5", "currency": "PTS"}});
    let (status, body) = h.call(Method::POST, "gadgets", Some(document(points.clone()))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(code(&body), "moneyCurrency");

    add_currency(
        &h,
        json!({"code": "PTS", "name": "Points", "exponent": 0, "symbol": "pt"}),
    )
    .await;
    let created = h.create("gadgets", points).await;
    assert_eq!(
        created["attributes"]["price"],
        json!({"amount": "5", "currency": "PTS"})
    );
    let (status, body) = h
        .call(
            Method::POST,
            "gadgets",
            Some(document(
                json!({"name": "b", "price": {"amount": "5.5", "currency": "PTS"}}),
            )),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(code(&body), "moneyScale");

    // The packaged exponents stand beside it: USD has two digits, JPY none.
    let usd = h
        .create(
            "gadgets",
            json!({"name": "c", "price": {"amount": "1.5", "currency": "USD"}}),
        )
        .await;
    assert_eq!(usd["attributes"]["price"], json!({"amount": "1.50", "currency": "USD"}));
    let (status, body) = h
        .call(
            Method::POST,
            "gadgets",
            Some(document(
                json!({"name": "d", "price": {"amount": "0.5", "currency": "JPY"}}),
            )),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(code(&body), "moneyScale");
    h.stop().await;
}

/// R4, R6: a fixed-currency field takes the bare amount and refuses another code; the bound is in
/// minor units.
#[sqlx::test(migrations = false)]
async fn a_fixed_currency_field_takes_its_code(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    h.define("gadgets", Some("name"), gadgets_fields(), true).await;
    let created = h
        .create("gadgets", json!({"name": "a", "fee": {"amount": "1200"}}))
        .await;
    assert_eq!(
        created["attributes"]["fee"],
        json!({"amount": "1200", "currency": "JPY"})
    );
    for (fee, expected) in [
        (json!({"amount": "1", "currency": "USD"}), "moneyCurrency"),
        (json!({"amount": "-1"}), "moneyRange"),
        (json!({"amount": 5}), "type"),
    ] {
        let (status, body) = h
            .call(
                Method::POST,
                "gadgets",
                Some(document(json!({"name": "b", "fee": fee}))),
            )
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert_eq!(code(&body), expected, "{body}");
    }
    h.stop().await;
}

/// A pipeline create of `kind`: the committed record, or the refusal as text. The harness's gate
/// admits no entry for `fx-rates`, so the writes go straight through the pipeline, where the
/// validators and the range key are.
async fn try_create(h: &Harness, kind: &str, row: Value) -> Result<(), String> {
    let actor = Actor::Platform(core_metadata::actor::PlatformWriter::TESTING);
    let request = Request::testing(&actor, None, None);
    let collection = h.pipeline.registry().get(kind).unwrap();
    let mut tx =
        h.db.begin_tenant(&h.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    match h
        .pipeline
        .create(&mut Tx::Tenant(&mut tx), &request, collection, record(row))
        .await
    {
        Ok(written) => {
            h.commit(tx, written.pending, false).await;
            Ok(())
        }
        Err(error) => Err(format!("{error:?}")),
    }
}

/// R13: two rates of one pair and source cannot cover a day twice (`RANGE_OVERLAP`), by the
/// database's own exclusion constraint; a pair, a rate and a currency are checked.
#[sqlx::test(migrations = false)]
async fn fx_rates_refuse_an_overlap_and_a_bad_pair(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let rate = |from: &str, to: Option<&str>| {
        let mut row = json!({"base": "EUR", "quote": "USD", "rate": "1.1", "source": "ecb", "validFrom": from});
        if let Some(to) = to {
            row["validTo"] = json!(to);
        }
        row
    };
    try_create(&h, "fx-rates", rate("2026-01-01", Some("2026-01-31")))
        .await
        .unwrap();
    let overlap = try_create(&h, "fx-rates", rate("2026-01-31", Some("2026-02-10")))
        .await
        .unwrap_err();
    assert!(
        overlap.contains("RANGE_OVERLAP") || overlap.contains("rk_fx_rate"),
        "{overlap}"
    );
    try_create(&h, "fx-rates", rate("2026-02-01", Some("2026-02-10")))
        .await
        .unwrap();

    let bad = |base: &str, quote: &str, rate: &str| json!({"base": base, "quote": quote, "rate": rate, "source": "ecb", "validFrom": "2027-01-01"});
    for (row, expected) in [
        (bad("EUR", "EUR", "1"), "fxPair"),
        (bad("EUR", "USD", "0"), "fxRate"),
        (bad("EUR", "ZZZ", "1"), "moneyCurrency"),
    ] {
        let refused = try_create(&h, "fx-rates", row).await.unwrap_err();
        assert!(refused.contains(expected), "{expected}: {refused}");
    }
    h.stop().await;
}

/// R11: a currency is never deleted; its exponent never changes.
#[sqlx::test(migrations = false)]
async fn a_currency_is_deactivated_never_deleted(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (status, body) = h.call(Method::GET, "currencies?filter[code][eq]=USD", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let usd = body["data"][0]["id"].as_str().unwrap().to_owned();
    let (status, body) = h.call(Method::DELETE, &format!("currencies/{usd}"), None).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(code(&body), "CURRENCY_RETAINED");
    let (status, body) = h
        .call(
            Method::PATCH,
            &format!("currencies/{usd}"),
            Some(document(json!({"exponent": 3}))),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(code(&body), "immutable");
    h.stop().await;
}

/// R25, R27: a filter or sort on an amount needs one currency; the currency member filters
/// freely; comparisons are in minor units, exact; a bare field sorts by currency, then amount.
#[sqlx::test(migrations = false)]
async fn amount_filters_and_sorts_are_currency_closed(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    h.define("gadgets", Some("name"), gadgets_fields(), true).await;
    for (name, price, fee) in [
        ("a", ("10.00", "USD"), "100"),
        ("b", ("2.50", "USD"), "300"),
        ("c", ("9.99", "EUR"), "200"),
    ] {
        h.create(
            "gadgets",
            json!({"name": name, "price": {"amount": price.0, "currency": price.1}, "fee": {"amount": fee}}),
        )
        .await;
    }
    let names = |body: &Value| -> Vec<String> {
        body["data"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["attributes"]["name"].as_str().unwrap().to_owned())
            .collect()
    };

    // An amount alone is open: refused with the code a client can act on.
    let (status, body) = h
        .call(Method::GET, "gadgets?filter[price.amount][gte]=5.00", None)
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["errors"][0]["meta"]["code"], "moneyCurrencyOpen", "{body}");
    let (status, body) = h.call(Method::GET, "gadgets?sort=price.amount", None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["errors"][0]["meta"]["code"], "moneyCurrencyOpen", "{body}");
    let (status, body) = h.call(Method::GET, "gadgets?filter[price]=x", None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");

    // One pinned currency closes it; the value is read in that currency's exponent.
    let (status, body) = h
        .call(
            Method::GET,
            "gadgets?filter[price.currency][eq]=USD&filter[price.amount][gte]=5.00&sort=price.amount",
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(names(&body), ["a"]);
    let (status, body) = h
        .call(
            Method::GET,
            "gadgets?filter[price.currency][eq]=USD&filter[price.amount][lt]=1.234",
            None,
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");

    // A fixed-currency field is closed by itself.
    let (status, body) = h
        .call(Method::GET, "gadgets?filter[fee.amount][gt]=100&sort=-fee.amount", None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(names(&body), ["b", "c"]);

    // The bare field sorts by currency code, then amount: never mixed.
    let (status, body) = h.call(Method::GET, "gadgets?sort=price", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(names(&body), ["c", "b", "a"]);
    let (status, body) = h
        .call(Method::GET, "gadgets?filter[price.currency][in]=EUR,JPY", None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(names(&body), ["c"]);
    // `_aggregate`: an amount is summed per currency (R28), never across them (R25).
    let (status, body) = h.call(Method::GET, "gadgets/_aggregate?sumOf=price.amount", None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["errors"][0]["meta"]["code"], "moneyCurrencyOpen", "{body}");
    let (status, body) = h.call(Method::GET, "gadgets/_aggregate?groupBy=price", None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let (status, body) = h
        .call(
            Method::GET,
            "gadgets/_aggregate?groupBy=price.currency&sumOf=price.amount",
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    // R28: the sum is a money object, rounded once, never a bare number.
    let text = body.to_string();
    assert!(
        text.contains(r#"{"amount":"12.50","currency":"USD"}"#)
            && text.contains(r#"{"amount":"9.99","currency":"EUR"}"#),
        "{body}"
    );
    // A sparse fieldset serves the whole money object (both columns are read).
    let (status, body) = h
        .call(Method::GET, "gadgets?fields[gadgets]=name,price&sort=name", None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["data"][0]["attributes"]["price"],
        json!({"amount": "10.00", "currency": "USD"}),
        "{body}"
    );
    h.stop().await;
}

/// R9: a MONEY field is not a record's display field, at definition or on a later change.
#[sqlx::test(migrations = false)]
async fn a_money_field_is_not_a_display_field(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let refused = h
        .define_with("gadgets", gadgets_fields(), json!({"displayField": "price"}))
        .await
        .unwrap_err();
    assert!(format!("{refused:?}").contains("moneyKey"), "{refused:?}");
    h.define_with("gadgets", gadgets_fields(), json!({"displayField": "name"}))
        .await
        .unwrap();
    h.stop().await;
}

/// R31: a version of a tracked collection holds the money object, a change of currency alone is a
/// change of the value (one `changedFields` entry), and the snapshot is the wire object.
#[sqlx::test(migrations = false)]
async fn history_carries_the_money_object(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    super::history_it::tracked(&h, gadgets_fields()).await;
    let record = id(&h
        .create(
            "gadgets",
            json!({"name": "a", "price": {"amount": "5.00", "currency": "USD"}}),
        )
        .await);
    let path = format!("gadgets/{record}");
    // The currency alone changes: one entry, the value.
    let (status, body) = h
        .call(
            Method::PATCH,
            &path,
            Some(document(json!({"price": {"amount": "5.00", "currency": "EUR"}}))),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    // The same value again writes no version.
    let (status, _) = h
        .call(
            Method::PATCH,
            &path,
            Some(document(json!({"price": {"amount": "5.00", "currency": "EUR"}}))),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let (status, body) = h.call(Method::GET, &format!("{path}/_history"), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let rows = body["data"].as_array().unwrap();
    assert_eq!(rows.len(), 2, "{body}");
    assert_eq!(rows[0]["attributes"]["changedFields"], json!(["price"]), "{body}");
    assert_eq!(
        rows[0]["attributes"]["snapshot"]["price"],
        json!({"amount": "5.00", "currency": "EUR"}),
        "{body}"
    );
    assert_eq!(
        rows[1]["attributes"]["snapshot"]["price"],
        json!({"amount": "5.00", "currency": "USD"}),
        "{body}"
    );
    h.stop().await;
}

/// R22: a formula field that converts reads the tenant's rates as they stand at the read: the
/// served value is the converted money object, and a rate that is not valid leaves it null.
#[sqlx::test(migrations = false)]
async fn a_formula_field_converts_with_the_live_rates(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    h.define(
        "gadgets",
        Some("name"),
        json!([
            {"name": "name", "type": "STRING", "required": true},
            {"name": "price", "type": "MONEY"},
            {"name": "on", "type": "DATE"},
            {"name": "eur", "type": "FORMULA",
             "formula": {"expression": "CONVERT(price, \"EUR\", on, \"HALF_EVEN\", \"ecb\")", "returnType": "MONEY"}},
        ]),
        true,
    )
    .await;
    try_create(
        &h,
        "fx-rates",
        json!({"base": "USD", "quote": "EUR", "rate": "0.90", "source": "ecb", "validFrom": "2026-01-01"}),
    )
    .await
    .unwrap();
    let record = id(&h
        .create(
            "gadgets",
            json!({"name": "a", "price": {"amount": "10.00", "currency": "USD"}, "on": "2026-02-01"}),
        )
        .await);
    let (status, body) = h.call(Method::GET, &format!("gadgets/{record}"), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["data"]["attributes"]["eur"],
        json!({"amount": "9.00", "currency": "EUR"}),
        "{body}"
    );
    h.stop().await;
}
