//! p2/15 on migrated PostgreSQL: atomic validation/outbox and ConfigChanged-only snapshots.
use super::*;

async fn outbox_count(h: &Harness) -> i64 {
    let mut admin = h.tdb.admin().await;
    sqlx::query_scalar("SELECT count(*) FROM outbox WHERE tenant_id = $1")
        .bind(h.scope.id().as_uuid())
        .fetch_one(&mut admin)
        .await
        .unwrap()
}

#[sqlx::test(migrations = false)]
async fn merged_dependency_rejection_leaves_storage_and_outbox_unchanged(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let h = Harness::new(pool, connect).await;
    h.define("tickets",None,json!([
        {"name":"state","type":"PICKLIST","picklist":{"values":[{"value":"open"},{"value":"closed"}]}},
        {"name":"tags","type":"MULTI_PICKLIST","picklist":{"values":[{"value":"open"},{"value":"closed"}],"dependency":{"field":"state","mapping":{"open":["open"],"closed":["closed"]}}}}
    ]),true).await;
    let created = h.create("tickets", json!({"state":"open","tags":["open"]})).await;
    let id = created["id"].as_str().unwrap();
    let count = outbox_count(&h).await;
    let (status, error) = h
        .call(
            Method::PATCH,
            &format!("tickets/{id}"),
            Some(document(json!({"state":"closed"}))),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{error}");
    assert_eq!(error["errors"][0]["code"], "picklist_dependency");
    assert_eq!(error["errors"][0]["source"]["pointer"], "/data/attributes/tags");
    assert_eq!(outbox_count(&h).await, count);
    let (_, read) = h.call(Method::GET, &format!("tickets/{id}"), None).await;
    assert_eq!(read["data"]["attributes"]["state"], "open");
    assert_eq!(read["data"]["attributes"]["tags"], json!(["open"]));
    let (status, body) = h
        .call(
            Method::PATCH,
            &format!("tickets/{id}"),
            Some(document(json!({"state":"closed","tags":[]}))),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

#[sqlx::test(migrations = false)]
async fn global_options_change_only_on_committed_config_delivery(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let source = h
        .create(
            "global-picklists",
            json!({"name":"ticket_status","values":[{"value":"open","label":"Open"}]}),
        )
        .await;
    h.define(
        "tickets",
        None,
        json!([{ "name":"state","type":"PICKLIST","picklist":{"global":"ticket_status"}}]),
        true,
    )
    .await;
    let source_id = id_of(&record(source));
    let actor = h.actor();
    let request = Request::testing(&actor, None, None);
    let global = h.pipeline.registry().get("global-picklists").unwrap();
    let mut tx =
        h.db.begin_tenant(&h.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let written = h
        .pipeline
        .update(
            &mut Tx::Tenant(&mut tx),
            &request,
            global,
            source_id,
            record(json!({"values":[{"value":"open","label":"Available"}]})),
        )
        .await
        .unwrap();
    let receipts = h.emitter.outbox().commit(tx, written.pending).await.unwrap();
    let mut read =
        h.db.begin_tenant(&h.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let old = h.engine.resolve(&mut read, "tickets", Fresh::Registry).await.unwrap();
    assert_eq!(
        old.collection.field("state").unwrap().spec.picklist.as_ref().unwrap()["values"][0]["label"],
        "Open"
    );
    read.rollback().await.unwrap();
    for receipt in &receipts {
        h.dispatcher.echo(receipt).await.unwrap();
    }
    let mut read =
        h.db.begin_tenant(&h.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let new = h.engine.resolve(&mut read, "tickets", Fresh::Registry).await.unwrap();
    assert_eq!(
        new.collection.field("state").unwrap().spec.picklist.as_ref().unwrap()["values"][0]["label"],
        "Available"
    );
    // The earlier immutable snapshot still describes the earlier write.
    assert_eq!(
        old.collection.field("state").unwrap().spec.picklist.as_ref().unwrap()["values"][0]["label"],
        "Open"
    );
    read.rollback().await.unwrap();
}

#[sqlx::test(migrations = false)]
async fn native_array_filters_match_order_and_null_matrix(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    h.define(
        "selections",
        None,
        json!([{ "name":"tags","type":"MULTI_PICKLIST","picklist":{"values":[],"restricted":false} }]),
        true,
    )
    .await;
    let mut ids = Vec::new();
    for tags in [json!(["a", "b"]), json!(["b", "a"]), json!([]), Value::Null] {
        let resource = h.create("selections", json!({"tags":tags})).await;
        ids.push(resource["id"].as_str().unwrap().to_owned());
    }
    for (operator, operand, expected) in [
        ("contains", "a", vec![0, 1]),
        ("containsAny", "[]", vec![]),
        ("containsAll", "[]", vec![0, 1, 2]),
        ("containsAny", "[\"a\",\"x\"]", vec![0, 1]),
        ("containsAll", "[\"a\",\"a\"]", vec![0, 1]),
        ("eq", "[\"a\",\"b\"]", vec![0]),
        ("eq", "[]", vec![2]),
        ("neq", "[\"a\",\"b\"]", vec![1, 2]),
        ("isnull", "true", vec![3]),
        ("isnull", "false", vec![0, 1, 2]),
    ] {
        let parameter = format!("filter[tags][{operator}]");
        let mut url = reqwest::Url::parse("http://fixture.example/").unwrap();
        url.query_pairs_mut().append_pair(&parameter, operand);
        let (status, body) = h
            .call(Method::GET, &format!("selections?{}", url.query().unwrap()), None)
            .await;
        assert_eq!(status, StatusCode::OK, "{operator}={operand}: {body}");
        let mut actual: Vec<String> = body["data"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["id"].as_str().unwrap().to_owned())
            .collect();
        actual.sort();
        let mut expected: Vec<String> = expected.into_iter().map(|index| ids[index].clone()).collect();
        expected.sort();
        assert_eq!(actual, expected, "{operator}={operand}");
    }
    for (parameter, operand) in [
        ("filter[tags][eq]", "not-json"),
        ("filter[tags][eq]", "[1]"),
        ("filter[tags][containsAll]", "null"),
        ("filter[tags][starts]", "a"),
        ("sort", "tags"),
    ] {
        let mut url = reqwest::Url::parse("http://fixture.example/").unwrap();
        url.query_pairs_mut().append_pair(parameter, operand);
        let (status, body) = h
            .call(Method::GET, &format!("selections?{}", url.query().unwrap()), None)
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert_eq!(body["errors"][0]["code"], "INVALID_QUERY");
        assert_eq!(body["errors"][0]["source"]["parameter"], parameter);
    }
}

#[sqlx::test(migrations = false)]
async fn invalid_new_default_points_at_default_and_rolls_back_definition(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let h = Harness::new(pool, connect).await;
    let parent = h
        .define("tickets", None, json!([{ "name":"notes","type":"STRING" }]), true)
        .await;
    let count = outbox_count(&h).await;
    let (status,body) = h.call(Method::POST,"fields",Some(json!({"data":{
        "type":"fields",
        "attributes":{"name":"state","fieldType":"PICKLIST","defaultValue":"missing","picklist":{"values":[{"value":"open"}]}},
        "relationships":{"collectionId":{"data":{"type":"collections","id":parent.to_string()}}}
    }}))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["errors"][0]["code"], "VALIDATION_FAILED");
    assert_eq!(body["errors"][0]["source"]["pointer"], "/data/attributes/defaultValue");
    assert_eq!(outbox_count(&h).await, count);
    let (status, read) = h
        .call(
            Method::GET,
            &format!("fields?filter[name][eq]=state&filter[collectionId][eq]={parent}"),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{read}");
    assert!(read["data"].as_array().unwrap().is_empty());
}

/// A field's write checks its own collection's picklists, not every collection's: a controller
/// in another collection is still refused, and a field written beside it is still admitted.
#[sqlx::test(migrations = false)]
async fn a_field_write_checks_its_own_collection(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    h.define(
        "tickets",
        None,
        json!([{ "name":"state","type":"PICKLIST","picklist":{"values":[{"value":"open"}]}}]),
        true,
    )
    .await;
    let orders = h
        .define("orders", None, json!([{ "name":"notes","type":"STRING" }]), true)
        .await;
    let field = |attributes: Value| {
        json!({"data":{
            "type":"fields",
            "attributes":attributes,
            "relationships":{"collectionId":{"data":{"type":"collections","id":orders.to_string()}}}
        }})
    };
    let (status, body) = h
        .call(
            Method::POST,
            "fields",
            Some(field(json!({"name":"tags","fieldType":"MULTI_PICKLIST","picklist":{
                "values":[{"value":"open"}],"dependency":{"field":"state","mapping":{"open":["open"]}}
            }}))),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        body["errors"][0]["source"]["pointer"], "/data/attributes/picklist",
        "{body}"
    );
    let (status, body) = h
        .call(
            Method::POST,
            "fields",
            Some(field(
                json!({"name":"kind","fieldType":"PICKLIST","picklist":{"values":[{"value":"a"}]}}),
            )),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}

/// Kn-dev spec p8/36 R41, C3: a list sorted by a picklist follows the option order, then the values
/// outside the options by value, then null; descending is the reverse. A global list's order is its
/// own, and a related sort follows the target's options.
#[sqlx::test(migrations = false)]
async fn picklist_sorts_by_position(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    h.create(
        "global-picklists",
        json!({"name":"severity","values":[{"value":"minor"},{"value":"major"},{"value":"critical"}]}),
    )
    .await;
    h.define(
        "tickets",
        None,
        json!([
            {"name":"state","type":"PICKLIST","picklist":{"restricted":false,"values":[
                {"value":"open"},{"value":"in_review"},{"value":"closed"}]}},
            {"name":"severity","type":"PICKLIST","picklist":{"global":"severity"}}
        ]),
        true,
    )
    .await;
    for (state, severity) in [
        (json!("closed"), "critical"),
        (json!("zeta"), "minor"),
        (json!(null), "major"),
        (json!("open"), "major"),
        (json!("alpha"), "critical"),
        (json!("in_review"), "minor"),
    ] {
        h.create("tickets", json!({"state": state, "severity": severity})).await;
    }
    let read = async |sort: &str, field: &str| -> Vec<Value> {
        let (status, body) = h.call(Method::GET, &format!("tickets?sort={sort}"), None).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let rows = body["data"].as_array().unwrap();
        rows.iter().map(|row| row["attributes"][field].clone()).collect()
    };
    let mut ordered = vec![
        json!("open"),
        json!("in_review"),
        json!("closed"),
        json!("alpha"),
        json!("zeta"),
        json!(null),
    ];
    assert_eq!(read("state", "state").await, ordered);
    ordered.reverse();
    assert_eq!(read("-state", "state").await, ordered);
    assert_eq!(
        read("severity", "severity").await,
        ["minor", "minor", "major", "major", "critical", "critical"].map(|v| json!(v))
    );
}
