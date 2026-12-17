//! Conditional fields over the real hooks (kn-dev spec p8/13): the tests that need the definition
//! version, the `ConfigChanged` handler or a flow's write.

use super::*;
use core_query::Fresh;

fn fields() -> Value {
    json!([
        {"name": "name", "type": "STRING", "required": true, "unique": true},
        {"name": "size", "type": "INTEGER"},
        {"name": "kind", "type": "STRING"},
    ])
}

/// The id of `field`'s row of `collection`, read from the database.
async fn field_id(h: &Harness, collection: &str, field: &str) -> Uuid {
    let mut tx =
        h.db.begin_tenant(&h.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let resolved = h
        .engine
        .resolve(&mut tx, collection, Fresh::Database { lock: false })
        .await
        .unwrap();
    tx.rollback().await.unwrap();
    resolved.collection.field(field).unwrap().id.unwrap()
}

/// `field`'s condition as `fresh` reads it.
async fn condition(h: &Harness, collection: &str, field: &str, fresh: Fresh) -> Option<String> {
    let mut tx =
        h.db.begin_tenant(&h.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let resolved = h.engine.resolve(&mut tx, collection, fresh).await.unwrap();
    tx.rollback().await.unwrap();
    resolved.collection.field(field).unwrap().applicable_when.clone()
}

/// R6: a condition is part of its collection's definition. A committed change reaches the registry
/// only through its `ConfigChanged` handler: without the echo this process still serves the old
/// definition, the database already holds the new one, and the echo's handler applies it.
#[sqlx::test(migrations = false)]
async fn condition_change_reloads_in_handler_only(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    h.define("gadgets", Some("name"), fields(), true).await;
    let kind = field_id(&h, "gadgets", "kind").await;
    h.system_update(FIELDS, kind, json!({"applicableWhen": "size > 2"}), false)
        .await;
    assert_eq!(condition(&h, "gadgets", "kind", Fresh::Registry).await, None);
    assert_eq!(
        condition(&h, "gadgets", "kind", Fresh::Database { lock: false })
            .await
            .as_deref(),
        Some("size > 2")
    );
    h.system_update(FIELDS, kind, json!({"applicableWhen": "size > 3"}), true)
        .await;
    assert_eq!(
        condition(&h, "gadgets", "kind", Fresh::Registry).await.as_deref(),
        Some("size > 3")
    );
    h.stop().await;
}

/// R6: a write on a pod that has not heard of a new condition finds the definition version moved,
/// retries from the database and meets the condition.
#[sqlx::test(migrations = false)]
async fn stale_pod_retries_after_condition_change(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    h.define("gadgets", Some("name"), fields(), true).await;
    let kind = field_id(&h, "gadgets", "kind").await;
    h.system_update(FIELDS, kind, json!({"applicableWhen": "size > 2"}), false)
        .await;
    let (status, body) = h
        .call(
            Method::POST,
            "gadgets",
            Some(document(json!({"name": "a", "size": 1, "kind": "x"}))),
        )
        .await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::BAD_REQUEST, "notApplicable"),
        "{body}"
    );
    assert_eq!(
        body["errors"][0]["source"]["pointer"], "/data/attributes/kind",
        "{body}"
    );
    assert_eq!(h.count("gadgets").await, 0);
    let created = h.create("gadgets", json!({"name": "b", "size": 5, "kind": "x"})).await;
    assert_eq!(created["attributes"]["kind"], "x");
    h.stop().await;
}

/// R14: a flow's record write runs stage 8a′ like any user write: a flow that changes the
/// controller must clear the field that stops applying.
#[sqlx::test(migrations = false)]
async fn flow_write_is_checked(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    h.define("gadgets", Some("name"), fields(), true).await;
    let kind = field_id(&h, "gadgets", "kind").await;
    h.system_update(FIELDS, kind, json!({"applicableWhen": "size > 2"}), true)
        .await;
    let created = h.create("gadgets", json!({"name": "a", "size": 5, "kind": "x"})).await;
    let record_id = crate::testing::parse_any(&id(&created)).unwrap();

    let actor = h.actor();
    let open = core_metadata::Admissions::testing_open();
    let literal = BTreeSet::new();
    let run = Uuid::now_v7();
    let write = async |body: Value| {
        let request = Request::workflow(&actor, &open, Some("run-1"), run, "gadgets", &literal);
        let mut tx =
            h.db.begin_tenant(&h.scope, kn_db::NodeBinding::root("test"))
                .await
                .unwrap();
        let resolved = h
            .engine
            .resolve(&mut tx, "gadgets", Fresh::Database { lock: true })
            .await
            .unwrap();
        let written = h
            .pipeline
            .update(
                &mut Tx::Tenant(&mut tx),
                &request,
                &resolved.collection,
                record_id,
                record(body),
            )
            .await;
        match written {
            Ok(written) => {
                h.commit(tx, written.pending, true).await;
                Ok(())
            }
            Err(error) => {
                tx.rollback().await.unwrap();
                Err(error)
            }
        }
    };
    let refused = write(json!({"size": 1})).await.unwrap_err();
    let core_metadata::WriteError::Validation(errors) = &refused else {
        panic!("not a validation error: {refused:?}");
    };
    assert_eq!(errors[0].field.as_deref(), Some("kind"));
    assert_eq!(errors[0].code(), "notApplicable");
    write(json!({"size": 1, "kind": null})).await.unwrap();
    h.stop().await;
}
