//! Seal rules over the real hooks (kn-dev spec p2/47): the tests that need the definition version,
//! the registries or the platform writers. They live here as the rule tests of spec p2/26 do: only
//! the core service has the migrations and the hooks wired together.

use super::*;
use core_model::SEAL_RULES;

/// A seal rule on `collection`, committed with its echo, so this process sees it.
async fn seal(h: &Harness, collection: Uuid, attributes: Value) -> Uuid {
    let actor = h.actor();
    let request = Request::testing(&actor, None, None);
    let seals = h.pipeline.registry().get(SEAL_RULES).unwrap();
    let mut body = json!({"collectionId": collection.to_string(), "errorMessage": "Sealed"});
    body.as_object_mut()
        .unwrap()
        .extend(attributes.as_object().unwrap().clone());
    let mut tx =
        h.db.begin_tenant(&h.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let written = h
        .pipeline
        .create(&mut Tx::Tenant(&mut tx), &request, seals, record(body))
        .await
        .unwrap();
    let id = id_of(&written.record);
    h.commit(tx, written.pending, true).await;
    id
}

fn sealed_when_big() -> Value {
    json!({"name": "big", "condition": "size > 5"})
}

/// R5, R6, R7: the write that makes the condition true passes; the next update and a delete are
/// refused `409 RECORD_SEALED` with the rule's message, and the record keeps its state.
#[sqlx::test(migrations = false)]
async fn a_sealed_record_refuses_update_and_delete(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let gadgets = h.define("gadgets", Some("name"), gadget_fields(), true).await;
    seal(&h, gadgets, sealed_when_big()).await;
    let created = h.create("gadgets", json!({"name": "a", "size": 1})).await;
    let id = super::id(&created);
    let (status, body) = h
        .call(
            Method::PATCH,
            &format!("gadgets/{id}"),
            Some(document(json!({"size": 9}))),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = h
        .call(
            Method::PATCH,
            &format!("gadgets/{id}"),
            Some(document(json!({"size": 10}))),
        )
        .await;
    assert_eq!((status, code(&body)), (StatusCode::CONFLICT, "RECORD_SEALED"), "{body}");
    assert_eq!(body["errors"][0]["detail"], "Sealed");
    assert_eq!(body["errors"][0]["meta"]["rule"], "big");
    assert_eq!(body["errors"][0]["meta"]["fields"], json!(["size"]));
    let (status, body) = h.call(Method::DELETE, &format!("gadgets/{id}"), None).await;
    assert_eq!((status, code(&body)), (StatusCode::CONFLICT, "RECORD_SEALED"), "{body}");
    assert_eq!(h.count("gadgets").await, 1);
    h.stop().await;
}

/// R2: a committed rule is in force on a pod that has not heard of it: the write finds the
/// definition version moved, retries from the database and meets the rule.
#[sqlx::test(migrations = false)]
async fn a_seal_write_makes_a_stale_pod_retry(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let gadgets = h.define("gadgets", Some("name"), gadget_fields(), true).await;
    let created = h.create("gadgets", json!({"name": "a", "size": 9})).await;
    let id = super::id(&created);
    let actor = h.actor();
    let request = Request::testing(&actor, None, None);
    let seals = h.pipeline.registry().get(SEAL_RULES).unwrap();
    let mut tx =
        h.db.begin_tenant(&h.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let body = record(json!({
        "collectionId": gadgets.to_string(), "name": "big", "condition": "size > 5", "errorMessage": "Sealed",
    }));
    let written = h
        .pipeline
        .create(&mut Tx::Tenant(&mut tx), &request, seals, body)
        .await
        .unwrap();
    // Committed without the echo: this process keeps the old definition.
    h.commit(tx, written.pending, false).await;
    let (status, body) = h.call(Method::DELETE, &format!("gadgets/{id}"), None).await;
    assert_eq!((status, code(&body)), (StatusCode::CONFLICT, "RECORD_SEALED"), "{body}");
    h.stop().await;
}

/// R11: the platform's own infrastructure writers are not bound by a tenant's seal, and every
/// other actor is.
#[sqlx::test(migrations = false)]
async fn platform_infrastructure_is_exempt(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let gadgets = h.define("gadgets", Some("name"), gadget_fields(), true).await;
    seal(&h, gadgets, json!({"name": "always", "condition": "true"})).await;
    let mut resolver =
        h.db.begin_tenant(&h.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let collection = h
        .engine
        .resolve(&mut resolver, "gadgets", Fresh::Registry)
        .await
        .unwrap()
        .collection;
    drop(resolver);
    let migrate = Actor::MIGRATE;
    let mut tx =
        h.db.begin_tenant(&h.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let request = Request::testing(&migrate, None, None);
    let created = h
        .pipeline
        .create(
            &mut Tx::Tenant(&mut tx),
            &request,
            &collection,
            record(json!({"name": "a", "size": 1})),
        )
        .await
        .unwrap();
    let id = id_of(&created.record);
    // The platform writer updates and deletes the sealed record.
    h.pipeline
        .update(
            &mut Tx::Tenant(&mut tx),
            &request,
            &collection,
            id,
            record(json!({"size": 2})),
        )
        .await
        .unwrap();
    // The admin user is bound.
    let admin = h.actor();
    let bound = Request::testing(&admin, None, None);
    let refused = h
        .pipeline
        .update(
            &mut Tx::Tenant(&mut tx),
            &bound,
            &collection,
            id,
            record(json!({"size": 3})),
        )
        .await;
    assert!(matches!(
        refused,
        Err(core_metadata::WriteError::Conflict {
            code: "RECORD_SEALED",
            ..
        })
    ));
    h.pipeline
        .delete(&mut Tx::Tenant(&mut tx), &request, &collection, id, true)
        .await
        .unwrap();
    drop(tx);
    h.stop().await;
}
