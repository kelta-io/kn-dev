//! Kn-dev spec p10/08: the erase operation, the legal hold check and the tombstone, through the
//! pipeline on a user collection.

use core_metadata::actor::PlatformWriter;
use core_metadata::erasure::{Cause, Mode, Outcome};

use super::*;

fn people_fields() -> Value {
    json!([
        {"name": "name", "type": "STRING", "classification": "pii"},
        {"name": "nick", "type": "STRING", "classification": "pii"},
        {"name": "city", "type": "STRING"},
    ])
}

/// R2: `nick` is replaced, not cleared (`_define` takes no erasure attribute, the fields API does).
async fn replace_nick(h: &Harness) {
    let (status, body) = h.call(Method::GET, "fields?filter[name][eq]=nick", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let id: Uuid = body["data"][0]["id"].as_str().unwrap().parse().unwrap();
    h.system_update(
        "fields",
        id,
        json!({"erasureAction": "replace", "erasureReplacement": "erased-{id}"}),
        true,
    )
    .await;
}

async fn erase(h: &Harness, collection: &str, id: &str, mode: Mode) -> Outcome {
    let id: Uuid = id.parse().unwrap();
    let mut tx =
        h.db.begin_tenant(&h.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let registry = h.pipeline.registry();
    let mut found = None;
    for user in core_storage::definition::load_all(&mut tx).await.unwrap() {
        if user.name == collection {
            found = Some(user.resolve(registry).unwrap());
        }
    }
    let collection = found.unwrap();
    let request = Request::platform(PlatformWriter::ERASURE, None, None);
    let outcome = h
        .pipeline
        .erase(
            &mut Tx::Tenant(&mut tx),
            &request,
            &collection,
            id,
            mode,
            Cause::default(),
            &mut Vec::new(),
        )
        .await
        .unwrap();
    tx.commit().await.unwrap();
    outcome
}

async fn tombstones(h: &Harness, id: &str) -> Vec<(String, Option<String>)> {
    let mut tx =
        h.db.begin_tenant(&h.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let rows = sqlx::query_as::<_, (String, Option<String>)>(
        "SELECT collection, erasure_mode FROM record_tombstone WHERE tenant_id = $1 AND record_id = $2::uuid",
    )
    .bind(h.scope.id().as_uuid())
    .bind(id)
    .fetch_all(tx.conn())
    .await
    .unwrap();
    tx.commit().await.unwrap();
    rows
}

/// R1, R2, R11, R12, R16, R36, R37: an anonymize clears the classified field, replaces the one that
/// says so, keeps the rest, stamps `erasedAt`, leaves a tombstone, is idempotent, and the erased
/// field takes no write afterwards.
#[sqlx::test(migrations = false)]
async fn anonymize_clears_keeps_and_tombstones(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    h.define("people", Some("city"), people_fields(), true).await;
    replace_nick(&h).await;
    let id = h
        .create("people", json!({"name": "Ada", "nick": "ada", "city": "London"}))
        .await["id"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(erase(&h, "people", &id, Mode::Anonymize).await, Outcome::Erased);
    let (status, body) = h.call(Method::GET, &format!("people/{id}"), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let attributes = &body["data"]["attributes"];
    assert_eq!(attributes["name"], Value::Null, "{body}");
    assert_eq!(attributes["nick"], json!(format!("erased-{id}")), "{body}");
    assert_eq!(attributes["city"], json!("London"), "{body}");
    assert!(attributes["erasedAt"].is_string(), "{body}");
    assert_eq!(
        tombstones(&h, &id).await,
        vec![("people".to_owned(), Some("anonymize".to_owned()))]
    );
    assert_eq!(erase(&h, "people", &id, Mode::Anonymize).await, Outcome::SkippedAlready);
    let doc = document(json!({"name": "Grace"}));
    let (status, body) = h
        .call(Method::PATCH, &format!("people/{id}"), Some(patch(&id, doc)))
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["errors"][0]["code"], json!("RECORD_ERASED"), "{body}");
    h.stop().await;
}

fn patch(id: &str, mut document: Value) -> Value {
    document["data"]["id"] = json!(id);
    document
}

/// R11, R13, R14, R16: a delete erasure removes the row and its history and leaves one tombstone
/// that names the mode; a missing record answers `skipped-already`.
#[sqlx::test(migrations = false)]
async fn delete_removes_row_and_history(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    h.define("people", Some("city"), people_fields(), true).await;
    let id = h.create("people", json!({"name": "Ada", "city": "London"})).await["id"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(erase(&h, "people", &id, Mode::Delete).await, Outcome::Erased);
    let (status, _) = h.call(Method::GET, &format!("people/{id}"), None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(
        tombstones(&h, &id).await,
        vec![("people".to_owned(), Some("delete".to_owned()))]
    );
    assert_eq!(erase(&h, "people", &id, Mode::Delete).await, Outcome::SkippedAlready);
    h.stop().await;
}

/// R28, R30, R31: a collection hold makes a delete `409 RECORD_ON_HOLD` and an erasure answer
/// `held`; releasing it lets both through.
#[sqlx::test(migrations = false)]
async fn a_hold_refuses_deletes_and_erasure(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    h.define("people", Some("city"), people_fields(), true).await;
    let id = h.create("people", json!({"name": "Ada", "city": "London"})).await["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let hold = h
        .create_document(
            "legal-holds",
            document(json!({"name": "case 7", "scopeType": "collection", "collection": "people"})),
        )
        .await;
    let hold_id = hold["id"].as_str().unwrap().to_owned();
    let (status, body) = h.call(Method::DELETE, &format!("people/{id}"), None).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["errors"][0]["code"], json!("RECORD_ON_HOLD"), "{body}");
    assert_eq!(
        erase(&h, "people", &id, Mode::Anonymize).await,
        Outcome::Held("case 7".to_owned())
    );
    let released = patch(&hold_id, document(json!({"status": "RELEASED"})));
    let (status, body) = h
        .call(Method::PATCH, &format!("legal-holds/{hold_id}"), Some(released))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(erase(&h, "people", &id, Mode::Anonymize).await, Outcome::Erased);
    h.stop().await;
}

/// R40: after a restore put an erased row's value back, `kn erasure reapply` clears it again,
/// idempotently; a tombstone naming a field that no longer exists fails and writes nothing.
/// `reapply_clears_a_restored_row_and_is_idempotent`, `reapply_fails_on_a_missing_field`.
#[sqlx::test(migrations = false)]
async fn reapply_clears_a_restored_row_and_is_idempotent(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    h.define("people", Some("city"), people_fields(), true).await;
    let id = h.create("people", json!({"name": "Ada", "city": "London"})).await["id"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(erase(&h, "people", &id, Mode::Anonymize).await, Outcome::Erased);
    let table = {
        let mut tx =
            h.db.begin_tenant(&h.scope, kn_db::NodeBinding::root("test"))
                .await
                .unwrap();
        let table = tx.user_table("people").unwrap().quoted();
        tx.commit().await.unwrap();
        table
    };
    // The restore: the backup still has the value and no `erasedAt`.
    h.tdb
        .run_as_platform(&format!(
            "UPDATE {table} SET name = 'Ada', erased_at = NULL WHERE id = '{id}'"
        ))
        .await;
    let registry = h.pipeline.registry();
    let first = crate::erasure_cli::reapply_tenant(&h.db, registry, &h.scope)
        .await
        .unwrap();
    assert_eq!((first.anonymized, first.deleted, first.problems.len()), (1, 0, 0));
    let (_, body) = h.call(Method::GET, &format!("people/{id}"), None).await;
    assert_eq!(body["data"]["attributes"]["name"], Value::Null, "{body}");
    assert_eq!(body["data"]["attributes"]["city"], json!("London"), "{body}");
    let again = crate::erasure_cli::reapply_tenant(&h.db, registry, &h.scope)
        .await
        .unwrap();
    assert_eq!((again.anonymized, again.deleted), (0, 0));
    // A restore from before a schema change: the tombstone names a field that is gone.
    h.tdb
        .run_as_platform(&format!(
            "UPDATE record_tombstone SET erased_fields = '[\"ghost\"]'::jsonb WHERE record_id = '{id}'"
        ))
        .await;
    let failed = crate::erasure_cli::reapply_tenant(&h.db, registry, &h.scope)
        .await
        .unwrap();
    assert_eq!(failed.problems.len(), 1, "{failed:?}");
    h.stop().await;
}
