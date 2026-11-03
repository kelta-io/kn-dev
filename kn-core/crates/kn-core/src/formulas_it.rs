//! Formula behavior through the real migrated PostgreSQL/pipeline/HTTP composition.
use super::*;

#[sqlx::test(migrations = false)]
async fn formula_projection_is_read_only_and_sparse(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    h.define(
        "formula_invoices",
        None,
        json!([
            {"name":"total","type":"FORMULA","formula":{"expression":"amount * 2","returnType":"NUMBER"}},
            {"name":"amount","type":"DOUBLE"}
        ]),
        true,
    )
    .await;
    let mut admin = h.tdb.admin().await;
    let columns: Vec<String> =
        sqlx::query_scalar("SELECT column_name FROM information_schema.columns WHERE table_name = 'formula_invoices'")
            .fetch_all(&mut admin)
            .await
            .unwrap();
    assert!(columns.iter().any(|name| name == "amount"), "{columns:?}");
    assert!(
        !columns.iter().any(|name| name == "total"),
        "computed output must have no physical column: {columns:?}"
    );
    let created = h.create("formula_invoices", json!({"amount":21})).await;
    assert_eq!(created["attributes"]["total"], json!(42));
    let id = created["id"].as_str().unwrap();
    let path = format!("formula_invoices/{id}");
    let (status, sparse) = h
        .call(Method::GET, &format!("{path}?fields[formula_invoices]=total"), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{sparse}");
    assert_eq!(sparse["data"]["attributes"]["total"], json!(42));
    assert!(sparse["data"]["attributes"].get("amount").is_none());
    let before: i64 = sqlx::query_scalar("SELECT count(*) FROM outbox WHERE tenant_id = $1")
        .bind(h.scope.id().as_uuid())
        .fetch_one(&mut admin)
        .await
        .unwrap();
    for supplied in [json!(42), Value::Null] {
        let (status, body) = h
            .call(
                Method::PATCH,
                &path,
                Some(document(json!({"amount":99,"total":supplied}))),
            )
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        let (_, current) = h.call(Method::GET, &path, None).await;
        assert_eq!(current["data"]["attributes"]["amount"], json!(21));
        assert_eq!(current["data"]["attributes"]["total"], json!(42));
    }
    let after: i64 = sqlx::query_scalar("SELECT count(*) FROM outbox WHERE tenant_id = $1")
        .bind(h.scope.id().as_uuid())
        .fetch_one(&mut admin)
        .await
        .unwrap();
    assert_eq!(after, before, "rejected computed writes must emit no events");
    drop(admin);
    for query in ["filter[total][eq]=42", "sort=total"] {
        let (status, body) = h.call(Method::GET, &format!("formula_invoices?{query}"), None).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    }
    h.rules.lock().unwrap().fields.insert(
        "formula_invoices".to_owned(),
        BTreeSet::from(["id".to_owned(), "total".to_owned()]),
    );
    let (status, hidden) = h.call(Method::GET, &path, None).await;
    assert_eq!(status, StatusCode::OK, "{hidden}");
    assert!(hidden["data"]["attributes"].get("total").is_none(), "{hidden}");
    h.stop().await;
}

#[sqlx::test(migrations = false)]
async fn formula_check_is_nonpersistent_and_setup_only(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let collection = h
        .define(
            "formula_samples",
            None,
            json!([{ "name":"amount", "type":"DOUBLE" }]),
            true,
        )
        .await;
    let request = |expression: &str| {
        json!({"data":{
            "type":"formula-checks",
            "attributes":{"expression":expression,"returnType":"NUMBER","values":{"amount":21}},
            "relationships":{"collectionId":{"data":{"type":"collections","id":collection.to_string()}}}
        }})
    };
    let text = request("amount * 2").to_string();
    let response = h
        .send(
            Method::POST,
            "formula-checks",
            Some(&text),
            &[("content-type", JSON_API)],
        )
        .await;
    assert_eq!(response.headers().get("cache-control").unwrap(), "no-store");
    assert!(response.headers().get("location").is_none());
    let (status, checked) = read(response).await;
    assert_eq!(status, StatusCode::CREATED, "{checked}");
    let (status, checked) = h
        .call(Method::POST, "formula-checks", Some(request("amount * 2")))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{checked}");
    assert_eq!(checked["data"]["attributes"]["valid"], true);
    assert_eq!(checked["data"]["attributes"]["preview"]["value"], json!(42));
    assert!(checked["data"]["attributes"]["environment"].is_object());
    let (status, invalid) = h
        .call(Method::POST, "formula-checks", Some(request("unknown + 1")))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{invalid}");
    assert_eq!(invalid["data"]["attributes"]["valid"], false);
    assert!(
        !invalid["data"]["attributes"]["diagnostics"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert_eq!(h.count("formula_samples").await, 0);
    let (status, body) = h.call(Method::GET, "formula-checks", None).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    h.rules
        .lock()
        .unwrap()
        .permissions
        .insert("CUSTOMIZE_APPLICATION".to_owned());
    let (status, body) = h.call(Method::POST, "formula-checks", Some(request("1"))).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    h.stop().await;
}
