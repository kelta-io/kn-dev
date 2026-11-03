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
    let request = Request {
        actor: &actor,
        correlation_id: None,
    };
    let global = h.pipeline.registry().get("global-picklists").unwrap();
    let mut tx = h.db.begin_tenant(&h.scope).await.unwrap();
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
    let mut read = h.db.begin_tenant(&h.scope).await.unwrap();
    let old = h.engine.resolve(&mut read, "tickets", Fresh::Registry).await.unwrap();
    assert_eq!(
        old.collection.field("state").unwrap().spec.picklist.as_ref().unwrap()["values"][0]["label"],
        "Open"
    );
    read.rollback().await.unwrap();
    for receipt in &receipts {
        h.dispatcher.echo(receipt).await.unwrap();
    }
    let mut read = h.db.begin_tenant(&h.scope).await.unwrap();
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
