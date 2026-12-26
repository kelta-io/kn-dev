//! Wire ids over the real record routes (kn-dev spec p10/09). Storage keeps UUIDs; every id a
//! client reads is `<prefix>_<22 characters>` and every id it sends must carry its collection's.

use super::*;

/// The wire id of `uuid` under `prefix`.
fn wire(prefix: &str, uuid: &str) -> String {
    kn_wire_id::encode(
        kn_wire_id::Prefix::parse(prefix).unwrap(),
        crate::testing::parse_any(uuid).unwrap(),
    )
}

async fn shop(h: &Harness) {
    h.define(
        "customers",
        Some("name"),
        json!([{"name": "name", "type": "STRING"}]),
        true,
    )
    .await;
    h.define(
        "invoices",
        None,
        json!([
            {"name": "number", "type": "STRING"},
            {"name": "customer", "type": "LOOKUP", "reference": {"collection": "customers"}},
        ]),
        true,
    )
    .await;
}

/// R14, R15, R17: a record, its relationships and its links serve wire ids; R21: its path takes only
/// the wire id of its own collection.
#[sqlx::test(migrations = false)]
async fn a_record_its_relationships_and_links_serve_wire_ids(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    shop(&h).await;
    let (_, created) = h
        .call_raw(Method::POST, "customers", Some(document(json!({"name": "Ann"}))))
        .await;
    let customer_id = id(&created["data"]);
    assert!(
        customer_id.starts_with(&format!("{}_", test_prefix("customers"))),
        "{customer_id}"
    );
    let (status, body) = h
        .call_raw(
            Method::POST,
            "invoices",
            Some(json!({"data": {"type": "invoices",
                "attributes": {"number": "A-1"},
                "relationships": {"customer": {"data": {"type": "customers", "id": customer_id}}}}})),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let invoice_id = id(&body["data"]);
    assert!(
        invoice_id.starts_with(&format!("{}_", test_prefix("invoices"))),
        "{invoice_id}"
    );
    assert_eq!(
        body["data"]["relationships"]["customer"]["data"]["id"],
        json!(customer_id),
        "{body}"
    );
    assert_eq!(
        body["data"]["relationships"]["createdBy"]["data"]["id"]
            .as_str()
            .map(|s| &s[..4]),
        Some("usr_"),
        "{body}"
    );
    assert!(
        body["data"]["links"]["self"].as_str().unwrap().ends_with(&invoice_id),
        "{body}"
    );

    let (status, read) = h.call_raw(Method::GET, &format!("invoices/{invoice_id}"), None).await;
    assert_eq!(status, StatusCode::OK, "{read}");

    // R21, R26: a bare UUID, another collection's id and a malformed one are the unknown record's 404.
    let bare = kn_wire_id::decode(&invoice_id).unwrap().1.to_string();
    for (sent, reason) in [
        (bare.as_str(), "bareUuid"),
        (customer_id.as_str(), "wrongIdPrefix"),
        ("xxx_short", "malformed"),
    ] {
        let (status, body) = h.call_raw(Method::GET, &format!("invoices/{sent}"), None).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{sent}: {body}");
        assert_eq!(body["errors"][0]["meta"]["reason"], json!(reason), "{sent}: {body}");
        assert_eq!(
            body["errors"][0]["meta"]["expectedPrefix"],
            json!(test_prefix("invoices")),
            "{sent}: {body}"
        );
    }
}

/// R22, R23: a body linkage and a filter value decode against the target's prefix.
#[sqlx::test(migrations = false)]
async fn body_and_query_ids_are_checked_against_their_prefix(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    shop(&h).await;
    let (_, created) = h
        .call_raw(Method::POST, "customers", Some(document(json!({"name": "Ann"}))))
        .await;
    let customer_id = id(&created["data"]);
    let bare = kn_wire_id::decode(&customer_id).unwrap().1.to_string();
    for (sent, reason) in [
        (bare.as_str(), "bareUuid"),
        ("usr_00000000000000000000zz", "wrongIdPrefix"),
    ] {
        let (status, body) = h
            .call_raw(
                Method::POST,
                "invoices",
                Some(json!({"data": {"type": "invoices", "attributes": {"number": "B"},
                    "relationships": {"customer": {"data": {"type": "customers", "id": sent}}}}})),
            )
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{sent}: {body}");
        assert_eq!(code(&body), "INVALID_ID", "{body}");
        assert_eq!(
            body["errors"][0]["source"]["pointer"], "/data/relationships/customer/data/id",
            "{body}"
        );
        assert_eq!(body["errors"][0]["meta"]["reason"], json!(reason), "{body}");
    }
    let (_, made) = h
        .call_raw(
            Method::POST,
            "invoices",
            Some(json!({"data": {"type": "invoices", "attributes": {"number": "C"},
                "relationships": {"customer": {"data": {"type": "customers", "id": customer_id}}}}})),
        )
        .await;
    let invoice = made["data"].clone();
    let (status, list) = h
        .call_raw(
            Method::GET,
            &format!("invoices?filter[customer][eq]={customer_id}"),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(list["data"].as_array().unwrap().len(), 1, "{list}");
    assert_eq!(list["data"][0]["id"], invoice["id"], "{list}");
    let (status, refused) = h
        .call_raw(Method::GET, &format!("invoices?filter[customer][eq]={bare}"), None)
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
    assert_eq!(code(&refused), "INVALID_QUERY", "{refused}");
    assert_eq!(refused["errors"][0]["meta"]["reason"], "bareUuid", "{refused}");
    let _ = wire;
}

#[derive(Debug)]
struct FixedMetadata(TenantId, Arc<core_query::MetadataSnapshot>);

impl core_query::CollectionSnapshotSource for FixedMetadata {
    fn snapshot(&self, tenant: TenantId) -> Option<Arc<core_query::MetadataSnapshot>> {
        (tenant == self.0).then(|| self.1.clone())
    }
}

/// P2/14: the authorization bundle can serve new collection definitions before the legacy
/// collection follower catches up. Their wire prefixes must come from the same bundle, including
/// references to other user collections (P10/09 R10, R22).
#[sqlx::test(migrations = false)]
async fn authorized_metadata_supplies_reference_prefixes_when_legacy_registry_lags(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let h = Harness::new(pool, connect).await;
    shop(&h).await;
    let (status, created) = h
        .call_raw(Method::POST, "customers", Some(document(json!({"name": "Ann"}))))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let customer_id = id(&created["data"]);
    let stored_id = kn_wire_id::decode(&customer_id).unwrap().1.to_string();

    let mut tx =
        h.db.begin_tenant_read(&h.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let mut collections = BTreeMap::new();
    for name in ["customers", "invoices"] {
        let definition = core_storage::definition::load_by_name(&mut tx, name, false)
            .await
            .unwrap()
            .unwrap();
        collections.insert(name.to_owned(), Arc::new(definition));
    }
    let snapshot = Arc::new(core_query::MetadataSnapshot {
        version: core_model::AuthorizationVersion {
            follower_epoch: 1,
            generation: 1,
            input_hash: [1; 32],
        },
        collections,
    });
    let legacy = UserCollections::new(h.db.clone(), Arc::new(Scopes(h.tenants.clone())));
    assert!(legacy.get(h.scope.id(), "customers").is_none());
    let engine =
        Engine::new(h.pipeline.clone(), legacy).with_metadata_source(Arc::new(FixedMetadata(h.scope.id(), snapshot)));
    let body = serde_json::to_vec(&json!({"data": {"type": "invoices", "attributes": {"number": "A-1"},
        "relationships": {"customer": {"data": {"type": "customers", "id": customer_id}}}}}))
    .unwrap();
    for fresh in [Fresh::Registry, Fresh::Database { lock: false }] {
        let invoice = engine.resolve(&mut tx, "invoices", fresh).await.unwrap();
        let sent =
            core_api::body::sent(&body, core_api::body::Target::Create("invoices"), &invoice.collection).unwrap();
        assert_eq!(sent.attributes["customer"], json!(stored_id));
        assert_eq!(invoice.collection.prefixes.wire("customers", &stored_id), customer_id);
    }
    let system = engine.resolve(&mut tx, "collections", Fresh::Registry).await.unwrap();
    assert_eq!(system.collection.prefixes.wire("customers", &stored_id), customer_id);
    tx.commit().await.unwrap();
    h.stop().await;
}
