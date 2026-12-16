#![allow(clippy::unwrap_used)]

use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};

use super::*;
use crate::hooks::{DeleteEffect, DeleteGuard, EffectHook, StoredRead};
use crate::testing::{Fixture, begin, body, count, events};

fn id(written: &Written) -> Uuid {
    Uuid::parse_str(written.record["id"].as_str().unwrap()).unwrap()
}

fn codes(error: &WriteError) -> Vec<String> {
    match error {
        WriteError::Validation(errors) => errors
            .iter()
            .map(|e| format!("{}:{}", e.field.as_deref().unwrap_or("-"), e.code()))
            .collect(),
        other => vec![format!("{}:{}", other.status(), other.code())],
    }
}

fn record_events(events: &[(String, Value)]) -> Vec<&(String, Value)> {
    events
        .iter()
        .filter(|(s, _)| s.starts_with("kelta.record.changed."))
        .collect()
}

fn config_events(events: &[(String, Value)]) -> Vec<&(String, Value)> {
    events.iter().filter(|(s, _)| s.starts_with("kn.config.")).collect()
}

/// R5: an API caller's server-only value is dropped; a platform writer's is stored; the record
/// event never carries it.
#[sqlx::test(migrations = false)]
async fn server_only_dropped_on_write_and_absent_on_read(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let api = f
        .create(&f.user(), "tools", json!({"name": "a", "secret": "s"}))
        .await
        .unwrap();
    assert_eq!(api.record["secret"], Value::Null);
    let platform = f
        .create(&Actor::MIGRATE, "tools", json!({"name": "b", "secret": "s"}))
        .await
        .unwrap();
    assert_eq!(platform.record["secret"], "s");
    let events = events(&f.tdb).await;
    for (_, envelope) in record_events(&events) {
        assert!(envelope["payload"]["data"].get("secret").is_none(), "{envelope}");
        assert!(envelope["payload"]["data"].get("name").is_some());
    }
    let snapshot: Value = {
        let mut admin = f.tdb.admin().await;
        sqlx::query_scalar("SELECT snapshot FROM record_version WHERE record_id = $1")
            .bind(id(&platform))
            .fetch_one(&mut admin)
            .await
            .unwrap()
    };
    assert!(snapshot.get("secret").is_none(), "R31: no server-only value in history");
}

/// R6, spec p2/24 Q3: every supplied value of a system-maintained field is refused, null and an
/// equal value included, from every writer but a platform writer holding the field.
#[sqlx::test(migrations = false)]
async fn system_maintained_rules(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let refused = f
        .create(&f.user(), "tools", json!({"name": "a", "stamp": "x"}))
        .await
        .unwrap_err();
    assert_eq!(codes(&refused), ["stamp:systemMaintained"]);
    let admin = Actor::PlatformAdmin {
        user_id: Uuid::now_v7(),
        home_tenant_id: f.tenant,
    };
    let refused = f
        .create(&admin, "tools", json!({"name": "trusted", "stamp": "x"}))
        .await
        .unwrap_err();
    assert_eq!(
        codes(&refused),
        ["stamp:systemMaintained"],
        "a platform admin is not exempt"
    );
    let refused = f
        .create(&f.user(), "tools", json!({"name": "a", "stamp": null}))
        .await
        .unwrap_err();
    assert_eq!(codes(&refused), ["stamp:systemMaintained"], "null is a supplied value");

    let writer = Actor::Platform(crate::PlatformWriter::TESTING);

    let b = f
        .create(&writer, "tools", json!({"name": "b", "stamp": "x"}))
        .await
        .unwrap();
    assert_eq!(b.record["stamp"], "x");
    let refused = f
        .update(&f.user(), "tools", id(&b), json!({"stamp": "x", "size": 6}))
        .await
        .unwrap_err();
    assert_eq!(
        codes(&refused),
        ["stamp:systemMaintained"],
        "an equal value is a supplied value"
    );
    let refused = f
        .update(&f.user(), "tools", id(&b), json!({"stamp": "y"}))
        .await
        .unwrap_err();
    assert_eq!(codes(&refused), ["stamp:systemMaintained"]);
    let changed = f.update(&writer, "tools", id(&b), json!({"stamp": "y"})).await.unwrap();
    assert_eq!(changed.record["stamp"], "y");
}

/// Spec p2/24 N8: an `Actor::User` write with no entry for its collection fails closed, and a
/// closed route cannot be built over a collection field grants can reach.
#[sqlx::test(migrations = false)]
async fn a_user_write_without_an_entry_is_refused(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let db = f.tdb.db();
    let mut tx = begin(&db, f.tenant).await;
    let user = f.user();
    let admissions = crate::Admissions::from_access_stage(None, None);
    let request = Request::caller(&user, &admissions, None, None);
    let refused = f
        .pipeline
        .create(
            &mut crate::Tx::Tenant(&mut tx),
            &request,
            f.collection("tools"),
            [("name".to_owned(), json!("a"))].into_iter().collect(),
        )
        .await
        .unwrap_err();
    assert!(matches!(refused, WriteError::Forbidden(_)), "{refused:?}");
    tx.rollback().await.unwrap();
    assert!(crate::Admissions::closed_route(f.collection("tools")).is_err());
}

/// Spec p2/24 N18: the backstop of the closure: a `FieldError` at a restricted field is the
/// uniform `403`, so a required check cannot answer from a field the caller may not write.
#[sqlx::test(migrations = false)]
async fn a_field_error_at_a_restricted_field_is_the_uniform_refusal(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let db = f.tdb.db();
    let mut tx = begin(&db, f.tenant).await;
    let user = f.user();
    let entry = crate::WriteAdmission::from_access_stage(crate::AdmissionFacts {
        read_only: ["name".to_owned()].into_iter().collect(),
        read: true,
        ..Default::default()
    });
    let admissions = crate::Admissions::from_access_stage(None, None).with("tools", entry);
    let request = Request::caller(&user, &admissions, None, None);
    let refused = f
        .pipeline
        .create(
            &mut crate::Tx::Tenant(&mut tx),
            &request,
            f.collection("tools"),
            [("size".to_owned(), json!(1))].into_iter().collect(),
        )
        .await
        .unwrap_err();
    assert!(matches!(refused, WriteError::Forbidden(_)), "{refused:?}");
    tx.rollback().await.unwrap();
}

/// R7: a collection-level immutable field refuses a change, accepts its stored value, and a
/// blank value is dropped.
#[sqlx::test(migrations = false)]
async fn collection_immutable_rules(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let a = f
        .create(&f.user(), "tools", json!({"name": "a", "code": "c1"}))
        .await
        .unwrap();
    let refused = f
        .update(&f.user(), "tools", id(&a), json!({"code": "c2"}))
        .await
        .unwrap_err();
    assert_eq!(codes(&refused), ["code:immutable"]);
    if let WriteError::Validation(errors) = &refused {
        assert_eq!(errors[0].message, "Field is immutable and cannot be updated");
    }
    for same in [json!("c1"), json!(""), json!("  "), Value::Null] {
        let kept = f
            .update(&f.user(), "tools", id(&a), json!({"code": same, "size": 4}))
            .await
            .unwrap();
        assert_eq!(kept.record["code"], "c1", "{same}");
    }
    // `fields.collectionId` is immutable in the kernel (R7).
    let fields = f.collection(core_model::kernel::FIELDS);
    assert!(fields.is_immutable("collectionId") && fields.is_immutable("columnName"));
}

/// C8: the field-level flag follows the same rule; errors come sorted by field.
#[sqlx::test(migrations = false)]
async fn field_immutable_same_value_accepted(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let a = f
        .create(&f.user(), "tools", json!({"name": "a", "serial": "s1", "code": "c1"}))
        .await
        .unwrap();
    f.update(&f.user(), "tools", id(&a), json!({"serial": "s1"}))
        .await
        .unwrap();
    let refused = f
        .update(&f.user(), "tools", id(&a), json!({"serial": "s2", "code": "c2"}))
        .await
        .unwrap_err();
    assert_eq!(codes(&refused), ["code:immutable", "serial:immutable"]);
}

/// Spec p1/08 review (X9, Q20): body audit values and an update's `id` are ignored, never
/// refused; the pipeline stamps its own.
#[sqlx::test(migrations = false)]
async fn body_audit_values_are_ignored(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let user = f.user();
    let foreign = Uuid::now_v7();
    let audit = json!({
        "createdAt": "2000-01-01T00:00:00Z", "createdBy": foreign,
        "updatedAt": "2000-01-01T00:00:00Z", "updatedBy": foreign
    });
    let mut create = audit.clone();
    create["name"] = json!("a");
    create["id"] = json!(foreign);
    let a = f.create(&user, "tools", create).await.unwrap();
    let Actor::User { user_id, .. } = user else {
        unreachable!()
    };
    assert_ne!(id(&a), foreign);
    assert_eq!(a.record["createdBy"], json!(user_id));
    assert_eq!(a.record["updatedBy"], json!(user_id));
    assert_ne!(a.record["createdAt"], "2000-01-01T00:00:00Z");

    let mut update = audit;
    update["id"] = json!(foreign);
    update["size"] = json!(9);
    let other = f.user();
    let b = f.update(&other, "tools", id(&a), update).await.unwrap();
    assert_eq!(id(&b), id(&a));
    assert_eq!(b.record["createdAt"], a.record["createdAt"], "createdAt kept");
    assert_eq!(b.record["createdBy"], json!(user_id), "createdBy kept");
    let Actor::User { user_id: other_id, .. } = other else {
        unreachable!()
    };
    assert_eq!(b.record["updatedBy"], json!(other_id));
}

/// C22: a foreign `tenantId` answers `400 systemMaintained` at `tenantId`; the bound one is
/// accepted.
#[sqlx::test(migrations = false)]
async fn foreign_tenant_id_refused(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let refused = f
        .create(&f.user(), "tools", json!({"name": "a", "tenantId": Uuid::now_v7()}))
        .await
        .unwrap_err();
    assert_eq!(codes(&refused), ["tenantId:systemMaintained"]);
    f.create(&f.user(), "tools", json!({"name": "a", "tenantId": f.tenant.as_uuid()}))
        .await
        .unwrap();
}

/// R4: a read-only collection refuses every API write; a platform writer still writes.
#[sqlx::test(migrations = false)]
async fn read_only_refuses_api_writes(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let refused = f
        .create(&f.user(), "permissions", json!({"name": "X"}))
        .await
        .unwrap_err();
    assert_eq!(codes(&refused), ["403:READ_ONLY_COLLECTION"]);
}

/// C23: system definition rows refuse API writes with `403`; `systemCollection` cannot be set.
#[sqlx::test(migrations = false)]
async fn system_definition_rows_refuse_api_writes(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let db = f.tdb.db();
    let (tools, code) = {
        let mut tx = begin(&db, f.tenant).await;
        let mut t = Tx::Tenant(&mut tx);
        let tools = store::find_by(&mut t, f.collection("collections"), "name", &json!("tools"))
            .await
            .unwrap();
        let code = store::find_by(&mut t, f.collection("fields"), "name", &json!("code"))
            .await
            .unwrap();
        let tools_id = tools[0]["id"].as_str().unwrap().to_owned();
        let code = code.into_iter().find(|r| r["collectionId"] == json!(tools_id)).unwrap();
        (
            Uuid::parse_str(&tools_id).unwrap(),
            Uuid::parse_str(code["id"].as_str().unwrap()).unwrap(),
        )
    };
    let refused = f
        .update(&f.user(), "collections", tools, json!({"description": "mine"}))
        .await
        .unwrap_err();
    assert_eq!(codes(&refused), ["403:FORBIDDEN"]);
    assert_eq!(
        refused.to_string(),
        "Collection 'tools' is defined by the core metadata package and cannot be changed through the API"
    );
    let refused = f.delete(&f.user(), "fields", code, true).await.unwrap_err();
    assert_eq!(
        refused.to_string(),
        "Field 'code' on collection 'tools' is a system definition and cannot be written through the API"
    );
    let refused = f
        .create(
            &f.user(),
            "fields",
            json!({"collectionId": tools, "name": "extra", "fieldType": "STRING"}),
        )
        .await
        .unwrap_err();
    assert_eq!(codes(&refused), ["403:FORBIDDEN"]);
    let refused = f
        .create(
            &f.user(),
            "collections",
            json!({"name": "mine", "systemCollection": true}),
        )
        .await
        .unwrap_err();
    assert_eq!(codes(&refused), ["systemCollection:systemMaintained"]);
    f.update(
        &Actor::MIGRATE,
        "collections",
        tools,
        json!({"description": "platform"}),
    )
    .await
    .unwrap();
}

/// C11: `data` and `log` collections write no version and no `ConfigChanged`.
#[sqlx::test(migrations = false)]
async fn data_and_log_kinds_write_no_version_or_config_event(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let revision = count(&f.tdb, "SELECT revision FROM authz_revision").await;
    for name in ["gadgets", "entries"] {
        let a = f.create(&f.user(), name, json!({"name": "a"})).await.unwrap();
        assert_eq!(a.version, None);
        f.update(&f.user(), name, id(&a), json!({"name": "b"})).await.unwrap();
        f.delete(&f.user(), name, id(&a), false).await.unwrap();
    }
    assert_eq!(count(&f.tdb, "SELECT count(*) FROM record_version").await, 0);
    assert!(config_events(&events(&f.tdb).await).is_empty());
    assert_eq!(
        count(&f.tdb, "SELECT revision FROM authz_revision").await,
        revision,
        "data/log writes never advance configuration authorization"
    );
}

/// C11: every kind emits the record-change event.
#[sqlx::test(migrations = false)]
async fn every_kind_emits_the_record_event(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    for name in ["tools", "gadgets", "entries"] {
        f.create(&f.user(), name, json!({"name": "a"})).await.unwrap();
    }
    let events = events(&f.tdb).await;
    let subjects: Vec<&str> = record_events(&events).iter().map(|(s, _)| s.as_str()).collect();
    let t = f.tenant.as_uuid();
    assert_eq!(
        subjects,
        [
            format!("kelta.record.changed.{t}.tools"),
            format!("kelta.record.changed.{t}.gadgets"),
            format!("kelta.record.changed.{t}.entries")
        ]
    );
}

/// C16: one `ConfigChanged` per committed write of a config record, with the version; a write
/// that changes no tracked attribute writes neither version nor event.
#[sqlx::test(migrations = false)]
async fn one_config_changed_per_committed_write(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let user = f.user();
    let a = f.create(&user, "tools", json!({"name": "a"})).await.unwrap();
    f.update(&user, "tools", id(&a), json!({"size": 5})).await.unwrap();
    let same = f.update(&user, "tools", id(&a), json!({"size": 5})).await.unwrap();
    assert!(!same.changed && same.version.is_none());
    f.delete(&user, "tools", id(&a), false).await.unwrap();
    let events = events(&f.tdb).await;
    let config = config_events(&events);
    let t = f.tenant.as_uuid();
    let Actor::User { user_id, .. } = user else {
        unreachable!()
    };
    let seen: Vec<(String, Value, Value, Value)> = config
        .iter()
        .map(|(s, e)| {
            assert_eq!(e["userId"], json!(user_id));
            assert!(e["correlationId"].is_string());
            (
                s.clone(),
                e["payload"]["change"].clone(),
                e["payload"]["version"].clone(),
                e["payload"]["changedFields"].clone(),
            )
        })
        .collect();
    assert_eq!(
        seen,
        [
            (
                format!("kn.config.tools.changed.{t}"),
                json!("created"),
                json!(1),
                json!([])
            ),
            (
                format!("kn.config.tools.changed.{t}"),
                json!("updated"),
                json!(2),
                json!(["size"])
            ),
            (
                format!("kn.config.tools.changed.{t}"),
                json!("deleted"),
                json!(3),
                json!([])
            )
        ]
    );
    assert_eq!(record_events(&events).len(), 3);
    assert_eq!(count(&f.tdb, "SELECT count(*) FROM record_version").await, 3);
}

/// C16: a rolled-back write enqueues nothing and leaves no version.
#[sqlx::test(migrations = false)]
async fn rollback_enqueues_nothing(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let db = f.tdb.db();
    let mut tx = begin(&db, f.tenant).await;
    let actor = f.user();
    let request = Request::testing(&actor, None, None);
    let written = f
        .pipeline
        .create(
            &mut Tx::Tenant(&mut tx),
            &request,
            f.collection("tools"),
            body(json!({"name": "a"})),
        )
        .await
        .unwrap();
    assert_eq!(written.pending.len(), 2, "ConfigChanged and the record event");
    tx.rollback().await.unwrap();
    assert!(events(&f.tdb).await.is_empty());
    assert_eq!(count(&f.tdb, "SELECT count(*) FROM record_version").await, 0);
    assert_eq!(count(&f.tdb, "SELECT count(*) FROM tool").await, 0);
}

/// C25.
#[sqlx::test(migrations = false)]
async fn new_ids_are_uuid_v7(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let a = f.create(&f.user(), "tools", json!({"name": "a"})).await.unwrap();
    let id = id(&a);
    assert_eq!(id.get_version_num(), 7);
    assert_eq!(a.record["id"].as_str().unwrap().len(), 36);
}

/// C27 and the spec p1/06 review: only a user of the tenant is stamped. A platform write, a
/// platform admin and a user of another tenant stamp `NULL` (history `SYSTEM`, or `IMPORT`
/// for the converter) and `userId: null`.
#[sqlx::test(migrations = false)]
async fn platform_write_stamps_null_actor(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let stranger = Actor::User {
        tenant_id: kn_db::TenantId::generate(),
        user_id: Uuid::now_v7(),
        via: None,
        credential: Default::default(),
    };
    let admin = Actor::PlatformAdmin {
        user_id: Uuid::now_v7(),
        home_tenant_id: kn_db::TenantId::generate(),
    };
    let converter = Actor::Platform(crate::PlatformWriter::CONVERTER);
    let cases = [
        (Actor::MIGRATE, "SYSTEM"),
        (converter, "IMPORT"),
        (stranger, "API"),
        (admin, "SYSTEM"),
    ];
    for (i, (actor, source)) in cases.iter().enumerate() {
        let a = f
            .create(actor, "tools", json!({"name": format!("t{i}")}))
            .await
            .unwrap();
        assert_eq!(a.record["createdBy"], Value::Null, "{actor:?}");
        assert_eq!(a.record["updatedBy"], Value::Null, "{actor:?}");
        let mut admin = f.tdb.admin().await;
        let (by, change_source): (Option<Uuid>, String) =
            sqlx::query_as("SELECT changed_by, change_source FROM record_version WHERE record_id = $1")
                .bind(id(&a))
                .fetch_one(&mut admin)
                .await
                .unwrap();
        assert_eq!(by, None, "{actor:?}");
        assert_eq!(change_source, *source, "{actor:?}");
    }
    assert!(events(&f.tdb).await.iter().all(|(_, e)| e["userId"].is_null()));
}

/// Spec p1/07 review: a delete guard asks for confirmation unless the request is confirmed;
/// effect hooks run after the store with the previous and stored record; delete effects
/// after the delete, all in the write's transaction.
#[sqlx::test(migrations = false)]
async fn hooks_run_at_their_stages(pool: PgPoolOptions, connect: PgConnectOptions) {
    type Log = Arc<Mutex<Vec<String>>>;
    struct Recorder(Log);
    impl EffectHook for Recorder {
        fn after_write<'a>(
            &'a self,
            _context: HookContext<'a>,
            _tx: &'a mut Tx<'_, '_>,
            previous: Option<&'a Record>,
            stored: &'a Record,
        ) -> BoxFuture<'a, Result<Vec<kn_outbox::PendingReceipt>, WriteError>> {
            let line = format!(
                "effect {} -> {}",
                previous.map_or(Value::Null, |p| p["name"].clone()),
                stored["name"]
            );
            self.0.lock().unwrap().push(line);
            Box::pin(async { Ok(Vec::new()) })
        }
    }
    impl DeleteGuard for Recorder {
        fn check<'a>(
            &'a self,
            _context: HookContext<'a>,
            _tx: &'a mut Tx<'_, '_>,
            record: &'a Record,
            confirmed: bool,
        ) -> BoxFuture<'a, Result<(), WriteError>> {
            self.0
                .lock()
                .unwrap()
                .push(format!("guard {} {confirmed}", record["name"]));
            Box::pin(async move {
                if confirmed {
                    Ok(())
                } else {
                    let mut meta = serde_json::Map::new();
                    meta.insert("records".into(), json!(1));
                    Err(WriteError::ConfirmationRequired {
                        detail: "confirm".into(),
                        meta,
                    })
                }
            })
        }

        fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
            // A test hook: it records `name`, and no test closes on it.
            Vec::new()
        }
    }
    impl DeleteEffect for Recorder {
        fn after_delete<'a>(
            &'a self,
            _context: HookContext<'a>,
            _tx: &'a mut Tx<'_, '_>,
            deleted: &'a Record,
        ) -> BoxFuture<'a, Result<(), WriteError>> {
            self.0.lock().unwrap().push(format!("deleted {}", deleted["name"]));
            Box::pin(async { Ok(()) })
        }
    }
    let log: Log = Arc::default();
    let recorder = Arc::new(Recorder(log.clone()));
    let hooks = Hooks::builder()
        .effect("gadgets", "recorder", recorder.clone())
        .delete_guard("gadgets", "recorder", recorder.clone())
        .delete_effect("gadgets", "recorder", recorder);
    let f = Fixture::with_hooks(pool, connect, hooks).await;
    let a = f.create(&f.user(), "gadgets", json!({"name": "a"})).await.unwrap();
    f.update(&f.user(), "gadgets", id(&a), json!({"name": "b"}))
        .await
        .unwrap();
    let refused = f.delete(&f.user(), "gadgets", id(&a), false).await.unwrap_err();
    assert_eq!(refused.status(), 409);
    assert_eq!(count(&f.tdb, "SELECT count(*) FROM gadget").await, 1);
    f.delete(&f.user(), "gadgets", id(&a), true).await.unwrap();
    assert_eq!(
        *log.lock().unwrap(),
        [
            "effect null -> \"a\"",
            "effect \"a\" -> \"b\"",
            "guard \"b\" false",
            "guard \"b\" true",
            "deleted \"b\""
        ]
    );
}

/// C14: revert writes the old snapshot as an update (a new version); reverting to the current
/// state writes nothing; a deleted record is `404`.
#[sqlx::test(migrations = false)]
async fn revert_restores_and_writes_a_new_version(pool: PgPoolOptions, connect: PgConnectOptions) {
    struct Anyone;
    impl RecordAccess for Anyone {
        fn can_read(&self, _: &Collection, _: Uuid) -> bool {
            true
        }
    }
    let f = Fixture::new(pool, connect).await;
    let user = f.user();
    let a = f.create(&user, "tools", json!({"name": "a", "size": 1})).await.unwrap();
    f.update(&user, "tools", id(&a), json!({"size": 2})).await.unwrap();
    let db = f.tdb.db();
    let revert = |version: i64| {
        let db = db.clone();
        let f = &f;
        let target = id(&a);
        async move {
            let mut tx = begin(&db, f.tenant).await;
            let request = Request::testing(&user, None, None);
            let result = f
                .pipeline
                .revert(
                    &mut Tx::Tenant(&mut tx),
                    &request,
                    f.collection("tools"),
                    target,
                    version,
                    &Anyone,
                )
                .await;
            f.finish(tx, result).await
        }
    };
    let reverted = revert(1).await.unwrap();
    assert_eq!(reverted.record["size"], 1);
    assert_eq!(reverted.version, Some(3));
    let again = revert(3).await.unwrap();
    assert!(
        !again.changed && again.version.is_none(),
        "reverting to the current state writes nothing"
    );
    f.delete(&user, "tools", id(&a), false).await.unwrap();
    assert_eq!(revert(1).await.unwrap_err().status(), 404, "no undelete (Q12)");
}

/// Spec p1/08 C6: an update's `updatedAt` is the later of now and the stored value plus 1 µs,
/// in microseconds.
#[test]
fn updated_at_strictly_increases() {
    // Kn-dev spec p4/11 C18: "now" is the request's one instant.
    let now = crate::extensions::WriteSession::new().now();
    let future = "2999-01-01T00:00:00.000001Z";
    assert_eq!(
        super::next_updated_at(Some(&Value::String(future.into())), now),
        Value::String("2999-01-01T00:00:00.000002Z".into())
    );
    let past = Value::String("2000-01-01T00:00:00Z".into());
    let next = super::next_updated_at(Some(&past), now);
    let next: jiff::Timestamp = next.as_str().unwrap().parse().unwrap();
    assert_eq!(next, now, "a stored stamp before the instant: the instant itself");
    assert_eq!(next.subsec_nanosecond() % 1000, 0, "microseconds only");
    // A stamp not after the stored one moves forward: one instant, a hundred updates.
    let mut previous = super::next_updated_at(None, now);
    for _ in 0..100 {
        let next = super::next_updated_at(Some(&previous), now);
        assert!(
            next.as_str().unwrap().parse::<jiff::Timestamp>().unwrap()
                > previous.as_str().unwrap().parse::<jiff::Timestamp>().unwrap()
        );
        previous = next;
    }
}

/// Spec p2/08 C16: an API caller's unknown attribute is refused `unknownAttribute` at its
/// pointer, nothing stored; audit values stay ignored; a platform writer is not screened.
#[sqlx::test(migrations = false)]
async fn unknown_attribute_is_refused_for_api_callers(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let refused = f
        .create(&f.user(), "tools", json!({"name": "a", "colour": "red", "amount": 3}))
        .await
        .unwrap_err();
    assert_eq!(codes(&refused), ["amount:unknownAttribute", "colour:unknownAttribute"]);
    match &refused {
        WriteError::Validation(errors) => {
            assert_eq!(errors[0].pointer(), "/data/attributes/amount");
            assert_eq!(errors[0].message, "Collection 'tools' has no attribute 'amount'");
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(count(&f.tdb, "SELECT count(*) FROM tool WHERE name = 'a'").await, 0);
    let created = f
        .create(&f.user(), "tools", json!({"name": "a", "createdBy": "someone"}))
        .await
        .unwrap();
    let refused = f
        .update(&f.user(), "tools", id(&created), json!({"colour": "red"}))
        .await
        .unwrap_err();
    assert_eq!(codes(&refused), ["colour:unknownAttribute"]);
    f.create(&Actor::MIGRATE, "tools", json!({"name": "b", "colour": "red"}))
        .await
        .unwrap();
}

/// Spec p2/06: one `count` quota on `tools` (rows whose `size` is 1), limit `limit`.
struct ToolQuota {
    limit: Result<Option<i64>, ()>,
}

impl crate::quota::QuotaRules for ToolQuota {
    fn rules(&self, collection: &str) -> Arc<[crate::quota::QuotaRule]> {
        if collection != "tools" {
            return Arc::from(Vec::new());
        }
        Arc::from(vec![crate::quota::QuotaRule {
            key: "quota.test-tools".into(),
            label: "Tools".into(),
            collection: "tools".into(),
            matching: vec![("size".into(), vec![json!(1)])],
            per: None,
            expires: None,
        }])
    }

    fn limit<'a>(
        &'a self,
        _tenant: kn_db::TenantId,
        _key: &'a str,
    ) -> futures::future::BoxFuture<'a, Result<Option<i64>, WriteError>> {
        let limit = self.limit;
        Box::pin(async move { limit.map_err(|()| WriteError::Internal("the limit is unreadable".into())) })
    }
}

async fn quota_fixture(pool: PgPoolOptions, connect: PgConnectOptions, limit: Result<Option<i64>, ()>) -> Fixture {
    let mut f = Fixture::new(pool, connect).await;
    f.pipeline = f.pipeline.clone().with_quota(Arc::new(ToolQuota { limit }));
    f
}

fn quota_meta(error: &WriteError) -> Value {
    match error {
        WriteError::Conflict { code, meta, .. } => {
            assert_eq!(*code, crate::quota::QUOTA_EXCEEDED);
            Value::Object(meta.clone())
        }
        other => panic!("expected QUOTA_EXCEEDED, got {other:?}"),
    }
}

/// Spec p2/06 → the quota stage: `Actor::Platform` (`migrate`, an install) never runs it.
#[sqlx::test(migrations = false)]
async fn quota_stage_skips_platform_actor(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = quota_fixture(pool, connect, Ok(Some(1))).await;
    f.create(&f.user(), "tools", json!({"name": "a", "size": 1}))
        .await
        .unwrap();
    let refused = f
        .create(&f.user(), "tools", json!({"name": "b", "size": 1}))
        .await
        .unwrap_err();
    assert_eq!(
        quota_meta(&refused),
        json!({"quota": "quota.test-tools", "kind": "tenant", "limit": 1, "used": 1})
    );
    assert_eq!(refused.status(), 409);
    f.create(&Actor::MIGRATE, "tools", json!({"name": "c", "size": 1}))
        .await
        .unwrap();
    f.create(&f.user(), "tools", json!({"name": "d", "size": 2}))
        .await
        .unwrap();
}

/// Spec p2/06 C4: an update that makes a row count is checked like a create.
#[sqlx::test(migrations = false)]
async fn quota_stage_checks_update_that_starts_counting(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = quota_fixture(pool, connect, Ok(Some(1))).await;
    f.create(&f.user(), "tools", json!({"name": "a", "size": 1}))
        .await
        .unwrap();
    let b = f
        .create(&f.user(), "tools", json!({"name": "b", "size": 2}))
        .await
        .unwrap();
    let refused = f
        .update(&f.user(), "tools", id(&b), json!({"size": 1}))
        .await
        .unwrap_err();
    assert_eq!(quota_meta(&refused)["used"], 1);
}

/// Spec p2/06 R15: a row already counted adds nothing, so its update passes even over the limit.
#[sqlx::test(migrations = false)]
async fn quota_stage_ignores_update_that_adds_nothing(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = quota_fixture(pool, connect, Ok(Some(1))).await;
    let a = f
        .create(&f.user(), "tools", json!({"name": "a", "size": 1}))
        .await
        .unwrap();
    f.create(&Actor::MIGRATE, "tools", json!({"name": "b", "size": 1}))
        .await
        .unwrap();
    f.update(&f.user(), "tools", id(&a), json!({"name": "a2"}))
        .await
        .unwrap();
}

/// Spec p2/06 C11: a limit that cannot be read fails the write; a `null` limit allows it.
#[sqlx::test(migrations = false)]
async fn quota_stage_fails_closed(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = quota_fixture(pool, connect, Err(())).await;
    let refused = f
        .create(&f.user(), "tools", json!({"name": "a", "size": 1}))
        .await
        .unwrap_err();
    assert_eq!(refused.status(), 500);
    let mut f = f;
    f.pipeline = f.pipeline.clone().with_quota(Arc::new(ToolQuota { limit: Ok(None) }));
    for name in ["a", "b", "c"] {
        f.create(&f.user(), "tools", json!({"name": name, "size": 1}))
            .await
            .unwrap();
    }
}

#[tokio::test]
async fn interleaved_request_clones_never_share_user_authorization_evidence() {
    #[derive(Debug)]
    struct Evidence {
        tenant: kn_db::TenantId,
        user: Uuid,
        admin: bool,
    }
    impl UserAuthorization for Evidence {
        fn tenant(&self) -> kn_db::TenantId {
            self.tenant
        }
        fn user(&self) -> crate::AuthSubject {
            crate::AuthSubject::User(self.user)
        }
        fn platform_admin(&self) -> bool {
            self.admin
        }
        fn authorization_version(&self) -> core_model::AuthorizationVersion {
            core_model::AuthorizationVersion {
                follower_epoch: 1,
                generation: 1,
                input_hash: [1; 32],
            }
        }
    }
    let registry = crate::testing::test_registry();
    let global = Pipeline::new(
        registry.clone(),
        Arc::new(Hooks::default()),
        Emitter::new(kn_outbox::Outbox::new(), || None),
    );
    let tenant = kn_db::TenantId::generate();
    let first = Uuid::now_v7();
    let second = Uuid::now_v7();
    let first_pipeline = global.with_user_authorization(Some(Arc::new(Evidence {
        tenant,
        user: first,
        admin: true,
    })));
    let second_pipeline = global.with_user_authorization(Some(Arc::new(Evidence {
        tenant,
        user: second,
        admin: false,
    })));
    let check = |pipeline: Pipeline, user: Uuid, admin| async move {
        let actor = Actor::User {
            tenant_id: tenant,
            user_id: user,
            via: None,
            credential: Default::default(),
        };
        let request = Request::testing(&actor, None, None);
        tokio::task::yield_now().await;
        let context = pipeline.context(pipeline.registry().get("tools").unwrap(), &request);
        let evidence = context.user_authorization.unwrap();
        assert_eq!(evidence.tenant(), tenant);
        assert_eq!(evidence.user(), crate::AuthSubject::User(user));
        assert_eq!(evidence.platform_admin(), admin);
        assert!(
            context.actor.is_api_caller(),
            "verified evidence never promotes the actor"
        );
        tokio::task::yield_now().await;
        assert_eq!(
            context.user_authorization.unwrap().user(),
            crate::AuthSubject::User(user)
        );
    };
    tokio::join!(
        check(first_pipeline, first, true),
        check(second_pipeline, second, false)
    );
    let actor = Actor::User {
        tenant_id: tenant,
        user_id: first,
        via: None,
        credential: Default::default(),
    };
    let request = Request::testing(&actor, None, None);
    assert!(
        global
            .context(registry.get("tools").unwrap(), &request)
            .user_authorization
            .is_none()
    );
}

/// Spec p2/26 → Where it runs: stage 8a sees what the validators passed, and quota sees what the
/// rules passed.
#[sqlx::test(migrations = false)]
async fn rules_run_between_validators_and_quota(pool: PgPoolOptions, connect: PgConnectOptions) {
    type Log = Arc<Mutex<Vec<&'static str>>>;
    struct Stages(Log);
    impl crate::hooks::ValidatorHook for Stages {
        fn validate<'a>(
            &'a self,
            _context: HookContext<'a>,
            _tx: &'a mut Tx<'_, '_>,
            _before: Option<&'a Record>,
            _after: &'a Record,
        ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
            self.0.lock().unwrap().push("validator");
            Box::pin(async { Ok(Vec::new()) })
        }
        fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
            Vec::new()
        }
    }
    impl crate::hooks::RuleHook for Stages {
        fn check<'a>(
            &'a self,
            _context: HookContext<'a>,
            _tx: &'a mut Tx<'_, '_>,
            _create: bool,
            _before: Option<&'a Record>,
            _after: &'a Record,
        ) -> BoxFuture<'a, Result<Vec<RuleWarning>, WriteError>> {
            self.0.lock().unwrap().push("rules");
            Box::pin(async { Ok(Vec::new()) })
        }
    }
    struct Quota(Log);
    impl crate::quota::QuotaRules for Quota {
        fn rules(&self, _collection: &str) -> Arc<[crate::quota::QuotaRule]> {
            self.0.lock().unwrap().push("quota");
            Arc::from(Vec::new())
        }
        fn limit<'a>(
            &'a self,
            _tenant: kn_db::TenantId,
            _key: &'a str,
        ) -> futures::future::BoxFuture<'a, Result<Option<i64>, WriteError>> {
            Box::pin(async { Ok(None) })
        }
    }
    let log: Log = Log::default();
    let stages = Arc::new(Stages(log.clone()));
    let hooks = crate::guards::SystemDefinitionGuard::bind(Hooks::builder())
        .validator("tools", "stages", stages.clone())
        .rules_every("stages", stages);
    let mut f = Fixture::with_hooks(pool, connect, hooks).await;
    f.pipeline = f.pipeline.clone().with_quota(Arc::new(Quota(log.clone())));
    let mut tools = f.collection("tools").clone();
    tools.rules = vec![core_model::ValidationRule {
        name: "always".to_owned(),
        expression: "true".to_owned(),
        message: "no".to_owned(),
        field: None,
        evaluate_on: core_model::RuleEvent::CreateAndUpdate,
        severity: core_model::RuleSeverity::Error,
        enforce_on_client: false,
    }];
    let user = f.user();
    let db = f.tdb.db();
    let mut tx = begin(&db, f.tenant).await;
    let request = Request::testing(&user, None, None);
    let written = f
        .pipeline
        .create(&mut Tx::Tenant(&mut tx), &request, &tools, body(json!({"name": "a"})))
        .await;
    f.finish(tx, written).await.unwrap();
    assert_eq!(*log.lock().unwrap(), ["validator", "rules", "quota"]);
}

/// Kn-dev spec p2/47 R13, R7: the seal admission runs on the locked record before the stale-write
/// precondition and before every field stage, binds every writer but a platform one, and a refusal
/// stores nothing.
#[sqlx::test(migrations = false)]
async fn seal_check_order(pool: PgPoolOptions, connect: PgConnectOptions) {
    type Log = Arc<Mutex<Vec<String>>>;
    struct Sealing(Log);
    impl crate::hooks::SealHook for Sealing {
        fn check<'a>(
            &'a self,
            _context: HookContext<'a>,
            _tx: &'a mut Tx<'_, '_>,
            write: crate::hooks::SealedWrite<'a>,
        ) -> BoxFuture<'a, Result<Vec<kn_outbox::PendingReceipt>, WriteError>> {
            self.0
                .lock()
                .unwrap()
                .push(format!("seal {}", if write.delete { "delete" } else { "update" }));
            Box::pin(async {
                Err(WriteError::Conflict {
                    code: crate::seal::RECORD_SEALED,
                    detail: "sealed".to_owned(),
                    meta: serde_json::Map::new(),
                })
            })
        }
    }
    struct Validating(Log);
    impl crate::hooks::ValidatorHook for Validating {
        fn validate<'a>(
            &'a self,
            _context: HookContext<'a>,
            _tx: &'a mut Tx<'_, '_>,
            _before: Option<&'a Record>,
            _after: &'a Record,
        ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
            self.0.lock().unwrap().push("validator".to_owned());
            Box::pin(async { Ok(Vec::new()) })
        }
        fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
            Vec::new()
        }
    }
    let log: Log = Log::default();
    let hooks = crate::guards::SystemDefinitionGuard::bind(Hooks::builder())
        .validator("tools", "validating", Arc::new(Validating(log.clone())))
        .seal_every("sealing", Arc::new(Sealing(log.clone())));
    let f = Fixture::with_hooks(pool, connect, hooks).await;
    let written = f
        .create(&Actor::MIGRATE, "tools", json!({"name": "a", "size": 1}))
        .await
        .unwrap();
    let id = Uuid::parse_str(written.record["id"].as_str().unwrap()).unwrap();
    log.lock().unwrap().clear();
    // The collection carries a seal rule, so the pipeline asks the hook.
    let mut tools = f.collection("tools").clone();
    tools.seals = vec![core_model::SealRule {
        name: "sealed".to_owned(),
        condition: "true".to_owned(),
        operations: core_model::SealOperations::BOTH,
        allowed_fields: Vec::new(),
        override_by: None,
        message: "sealed".to_owned(),
        allow_erasure: true,
    }];
    let user = f.user();
    let stale: &(dyn Fn(&Record) -> Result<(), WriteError> + Send + Sync) =
        &|_| Err(WriteError::Internal("the precondition ran".to_owned()));
    // An update and a delete: the seal answers first, the precondition and validators never run.
    let db = f.tdb.db();
    let mut tx = begin(&db, f.tenant).await;
    let request = Request::testing(&user, None, None);
    let refused = f
        .pipeline
        .update_if(
            &mut Tx::Tenant(&mut tx),
            &request,
            &tools,
            id,
            body(json!({"size": 2})),
            crate::pipeline::Protected::default(),
            stale,
        )
        .await;
    assert!(matches!(
        refused,
        Err(WriteError::Conflict {
            code: crate::seal::RECORD_SEALED,
            ..
        })
    ));
    drop(tx);
    let mut tx = begin(&db, f.tenant).await;
    let refused = f
        .pipeline
        .delete_if(&mut Tx::Tenant(&mut tx), &request, &tools, id, true, stale)
        .await;
    assert!(matches!(
        refused,
        Err(WriteError::Conflict {
            code: crate::seal::RECORD_SEALED,
            ..
        })
    ));
    drop(tx);
    assert_eq!(*log.lock().unwrap(), ["seal update", "seal delete"]);
    // A platform writer is not bound (R7).
    log.lock().unwrap().clear();
    let mut tx = begin(&db, f.tenant).await;
    let request = Request::testing(&Actor::MIGRATE, None, None);
    let updated = f
        .pipeline
        .update(&mut Tx::Tenant(&mut tx), &request, &tools, id, body(json!({"size": 3})))
        .await;
    f.finish(tx, updated).await.unwrap();
    assert_eq!(*log.lock().unwrap(), ["validator"]);
}

/// Spec p2/21 R5: a package server-only field is not protected: a platform writer's value stays
/// in the body and is stored, in the clear, as before.
#[sqlx::test(migrations = false)]
async fn a_platform_write_of_a_package_server_only_field_is_not_internal(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let f = Fixture::new(pool, connect).await;
    assert!(!f.collection("tools").has_protected());
    let written = f
        .create(&Actor::MIGRATE, "tools", json!({"name": "a", "secret": "s"}))
        .await
        .unwrap();
    assert_eq!(written.record["secret"], "s");
}

/// Spec p2/21 R11: an API caller's value of a package server-only field is dropped, not
/// refused, as spec p1/03 R5 has it.
#[sqlx::test(migrations = false)]
async fn a_package_server_only_value_is_still_dropped(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let written = f
        .create(&f.user(), "tools", json!({"name": "a", "secret": "s"}))
        .await
        .unwrap();
    assert_eq!(written.record["secret"], Value::Null);
}

/// Spec p2/21 R5: the store's refusal of a value names the field and its storage, never the
/// value.
#[sqlx::test(migrations = false)]
async fn a_store_error_never_names_a_value(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let refused = f
        .create(&Actor::MIGRATE, "tools", json!({"name": {"p221-sentinel-value": true}}))
        .await
        .unwrap_err();
    assert!(
        !format!("{refused} {refused:?}").contains("p221-sentinel-value"),
        "{refused}"
    );
}

/// Kn-dev spec p3/06 C5: a record tool's write takes a system-maintained value only on the user
/// collection it names, for a field the tenant sets (no audit field, companion or computed kind)
/// whose name the task writes literally; every other stage, field security included, runs as for
/// its actor.
#[sqlx::test(migrations = false)]
async fn workflow_lift_bounds(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let user = f.user();
    let open = crate::Admissions::testing_open();
    let run = Uuid::now_v7();
    let literal: std::collections::BTreeSet<String> = ["stamp", "createdBy"].map(str::to_owned).into();
    let request = Request::workflow(&user, &open, Some("run-1"), run, "tools", &literal);
    let field = |collection: &Collection, name: &str| collection.field(name).unwrap().clone();

    // A system collection: refused as for the actor.
    let tools = f.collection("tools");
    assert!(!request.may_maintain(tools, &field(tools, "stamp")));
    let db = f.tdb.db();
    let mut tx = begin(&db, f.tenant).await;
    let refused = f
        .pipeline
        .create(
            &mut crate::Tx::Tenant(&mut tx),
            &request,
            tools,
            body(json!({"name": "a", "stamp": "x"})),
        )
        .await
        .unwrap_err();
    assert_eq!(codes(&refused), ["stamp:systemMaintained"]);
    tx.rollback().await.unwrap();

    // The same definition as a user collection: only the literal, tenant-set field is taken.
    let mut users_own = tools.clone();
    users_own.origin = core_model::Origin::User;
    let stamp = field(&users_own, "stamp");
    assert!(request.may_maintain(&users_own, &stamp));
    let unnamed = std::collections::BTreeSet::new();
    let dynamic = Request::workflow(&user, &open, None, run, "tools", &unnamed);
    assert!(
        !dynamic.may_maintain(&users_own, &stamp),
        "a dynamic name is not literal"
    );
    let elsewhere = Request::workflow(&user, &open, None, run, "gadgets", &literal);
    assert!(!elsewhere.may_maintain(&users_own, &stamp), "another collection's task");
    let created_by = field(&users_own, "createdBy");
    assert!(created_by.audit);
    assert!(
        !request.may_maintain(&users_own, &created_by),
        "an audit field is dropped"
    );
    let mut computed = stamp.clone();
    computed.entry.computed = true;
    assert!(
        !request.may_maintain(&users_own, &computed),
        "a computed kind is dropped"
    );
    let mut derived = stamp.clone();
    derived.entry.platform_derived = true;
    assert!(
        !request.may_maintain(&users_own, &derived),
        "a platform-derived kind is dropped"
    );
    let mut numbered = stamp.clone();
    numbered.spec.auto_number = Some(serde_json::from_value(json!({"prefix": "INV-"})).unwrap());
    assert!(
        !request.may_maintain(&users_own, &numbered),
        "an auto-number is dropped: its value is the counter's"
    );
    let mut rolled = stamp.clone();
    rolled.spec.rollup = Some(
        serde_json::from_value(json!({"childCollection": "lines", "relationshipField": "tool", "function": "COUNT"}))
            .unwrap(),
    );
    assert!(!request.may_maintain(&users_own, &rolled), "a rollup is dropped");
    let mut companion = stamp.clone();
    companion.companion_of = Some("name".to_owned());
    assert!(!request.may_maintain(&users_own, &companion), "a companion is dropped");
    assert!(!Request::caller(&user, &open, None, None).may_maintain(&users_own, &stamp));

    // Field security still applies.
    let entry = crate::WriteAdmission::from_access_stage(crate::AdmissionFacts {
        read_only: ["name".to_owned()].into_iter().collect(),
        read: true,
        ..Default::default()
    });
    let restricted = crate::Admissions::from_access_stage(None, None).with("tools", entry);
    let request = Request::workflow(&user, &restricted, None, run, "tools", &literal);
    let mut tx = begin(&db, f.tenant).await;
    let refused = f
        .pipeline
        .create(
            &mut crate::Tx::Tenant(&mut tx),
            &request,
            tools,
            body(json!({"name": "a", "size": 1})),
        )
        .await
        .unwrap_err();
    assert!(matches!(refused, WriteError::Forbidden(_)), "{refused:?}");
    tx.rollback().await.unwrap();
}

/// kn-dev spec p4/03 C7: `MODULE_HOST`'s scope is closed. It writes `moduleWrite: host` types and
/// the service principal's collections only; a write of any other collection as the module host
/// is refused, whichever path reached the pipeline.
#[sqlx::test(migrations = false)]
async fn module_host_writes_nothing_else(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let host = Actor::Platform(crate::PlatformWriter::MODULE_HOST);
    let refused = f.create(&host, "tools", json!({"name": "t"})).await.unwrap_err();
    assert!(
        matches!(&refused, WriteError::Forbidden(message) if message.contains("tools")),
        "{refused:?}"
    );
    assert!(f.create(&Actor::MIGRATE, "tools", json!({"name": "t"})).await.is_ok());
}

/// Kn-dev spec p8/13: a stage 8a′ hook that records each write it sees and refuses it as R7 does.
#[derive(Default)]
struct Applicable {
    seen: Mutex<Vec<bool>>,
}

impl crate::hooks::ApplicabilityHook for Applicable {
    fn check<'a>(
        &'a self,
        _context: HookContext<'a>,
        _tenant: Option<kn_db::TenantId>,
        write: crate::hooks::Applicability<'a>,
    ) -> BoxFuture<'a, Result<std::collections::BTreeSet<String>, WriteError>> {
        self.seen.lock().unwrap().push(write.before.is_none());
        Box::pin(async {
            Err(WriteError::Validation(vec![FieldError::new(
                "code",
                crate::conditions::NOT_APPLICABLE,
                crate::conditions::NOT_APPLICABLE_DETAIL,
            )]))
        })
    }
}

/// `tools` whose `code` holds a condition and, when `rule` says, an `ERROR` rule.
fn conditional_tools(f: &Fixture, rule: Option<&str>) -> Collection {
    let mut tools = f.collection("tools").clone();
    tools
        .fields
        .iter_mut()
        .find(|field| field.name() == "code")
        .unwrap()
        .applicable_when = Some("size > 2".to_owned());
    tools.rules = rule
        .map(|expression| core_model::ValidationRule {
            name: "named".to_owned(),
            expression: expression.to_owned(),
            message: "no".to_owned(),
            field: None,
            evaluate_on: core_model::RuleEvent::CreateAndUpdate,
            severity: core_model::RuleSeverity::Error,
            enforce_on_client: false,
        })
        .into_iter()
        .collect();
    tools
}

async fn write_with(
    f: &Fixture,
    request: &Request<'_>,
    tools: &Collection,
    id: Option<Uuid>,
    value: Value,
) -> Result<Written, WriteError> {
    let db = f.tdb.db();
    let mut tx = begin(&db, f.tenant).await;
    let written = match id {
        None => {
            f.pipeline
                .create(&mut Tx::Tenant(&mut tx), request, tools, body(value))
                .await
        }
        Some(id) => {
            f.pipeline
                .update(&mut Tx::Tenant(&mut tx), request, tools, id, body(value))
                .await
        }
    };
    f.finish(tx, written).await
}

/// Kn-dev spec p8/13 R10: stage 7's and the validators' errors answer first, then the validation
/// rules' errors, and only a write that passed them reaches stage 8a′.
#[sqlx::test(migrations = false)]
async fn applicability_errors_follow_field_and_rule_errors(pool: PgPoolOptions, connect: PgConnectOptions) {
    struct Named;
    impl crate::hooks::ValidatorHook for Named {
        fn validate<'a>(
            &'a self,
            _context: HookContext<'a>,
            _tx: &'a mut Tx<'_, '_>,
            _before: Option<&'a Record>,
            after: &'a Record,
        ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
            let refused = after.get("name") == Some(&json!("validator"));
            Box::pin(async move {
                Ok(if refused {
                    vec![FieldError::new("name", crate::error::VALIDATION_FAILED, "no")]
                } else {
                    Vec::new()
                })
            })
        }
        fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
            Vec::new()
        }
    }
    impl crate::hooks::RuleHook for Named {
        fn check<'a>(
            &'a self,
            _context: HookContext<'a>,
            _tx: &'a mut Tx<'_, '_>,
            _create: bool,
            _before: Option<&'a Record>,
            after: &'a Record,
        ) -> BoxFuture<'a, Result<Vec<RuleWarning>, WriteError>> {
            let refused = after.get("name") == Some(&json!("rule"));
            Box::pin(async move {
                if refused {
                    Err(WriteError::Rule(vec![FieldError::new(
                        "name",
                        "VALIDATION_RULE_FAILED",
                        "no",
                    )]))
                } else {
                    Ok(Vec::new())
                }
            })
        }
    }
    let hook = Arc::new(Applicable::default());
    let hooks = crate::guards::SystemDefinitionGuard::bind(Hooks::builder())
        .validator("tools", "named", Arc::new(Named))
        .rules_every("named", Arc::new(Named))
        .applicability_every("applicable", hook.clone());
    let f = Fixture::with_hooks(pool, connect, hooks).await;
    let tools = conditional_tools(&f, Some("name = \"rule\""));
    let user = f.user();
    let request = Request::testing(&user, None, None);

    let missing = write_with(&f, &request, &tools, None, json!({"size": 1}))
        .await
        .unwrap_err();
    assert_eq!(codes(&missing), ["name:nullable"]);
    let validator = write_with(&f, &request, &tools, None, json!({"name": "validator"}))
        .await
        .unwrap_err();
    assert_eq!(codes(&validator), ["name:VALIDATION_FAILED"]);
    let rule = write_with(&f, &request, &tools, None, json!({"name": "rule"}))
        .await
        .unwrap_err();
    assert!(matches!(rule, WriteError::Rule(_)), "{rule:?}");
    assert!(hook.seen.lock().unwrap().is_empty());

    let refused = write_with(&f, &request, &tools, None, json!({"name": "a"}))
        .await
        .unwrap_err();
    assert_eq!(codes(&refused), ["code:notApplicable"]);
    assert_eq!(*hook.seen.lock().unwrap(), [true]);
}

/// Kn-dev spec p8/13 R14: stage 8a′ runs for a user, a platform admin and the approvals writer, and
/// skips exactly what stage 8a skips: the other platform writers and an integrity write.
#[sqlx::test(migrations = false)]
async fn applicability_skips_import_and_migration_only(pool: PgPoolOptions, connect: PgConnectOptions) {
    struct Passing(Applicable);
    impl crate::hooks::ApplicabilityHook for Passing {
        fn check<'a>(
            &'a self,
            _context: HookContext<'a>,
            _tenant: Option<kn_db::TenantId>,
            write: crate::hooks::Applicability<'a>,
        ) -> BoxFuture<'a, Result<std::collections::BTreeSet<String>, WriteError>> {
            self.0.seen.lock().unwrap().push(write.before.is_none());
            Box::pin(async { Ok(std::collections::BTreeSet::new()) })
        }
    }
    let hook = Arc::new(Passing(Applicable::default()));
    let hooks =
        crate::guards::SystemDefinitionGuard::bind(Hooks::builder()).applicability_every("applicable", hook.clone());
    let f = Fixture::with_hooks(pool, connect, hooks).await;
    let tools = conditional_tools(&f, None);
    let user = f.user();
    let admin = Actor::PlatformAdmin {
        user_id: Uuid::now_v7(),
        home_tenant_id: f.tenant,
    };

    let written = write_with(
        &f,
        &Request::testing(&user, None, None),
        &tools,
        None,
        json!({"name": "a"}),
    )
    .await
    .unwrap();
    write_with(
        &f,
        &Request::testing(&user, None, None),
        &tools,
        Some(id(&written)),
        json!({"size": 4}),
    )
    .await
    .unwrap();
    write_with(
        &f,
        &Request::testing(&admin, None, None),
        &tools,
        None,
        json!({"name": "b"}),
    )
    .await
    .unwrap();
    assert_eq!(*hook.0.seen.lock().unwrap(), [true, false, true]);

    write_with(
        &f,
        &Request::testing(&Actor::MIGRATE, None, None),
        &tools,
        None,
        json!({"name": "c"}),
    )
    .await
    .unwrap();
    let integrity = Request::testing(&user, None, None).keeping_integrity();
    write_with(&f, &integrity, &tools, Some(id(&written)), json!({"size": 5}))
        .await
        .unwrap();
    assert_eq!(hook.0.seen.lock().unwrap().len(), 3);

    // A collection without a condition never reaches the stage.
    let plain = f.collection("tools").clone();
    write_with(
        &f,
        &Request::testing(&user, None, None),
        &plain,
        None,
        json!({"name": "d"}),
    )
    .await
    .unwrap();
    assert_eq!(hook.0.seen.lock().unwrap().len(), 3);
}

/// Kn-dev spec p8/16 R16: derivation runs for every writer stage 8a judges: users, flows (a
/// workflow request) and the approvals writer; never the platform's other purposes nor the
/// cascade's lookup clear.
#[test]
fn derivation_skips_import_and_migration_only() {
    let user = Actor::User {
        tenant_id: kn_db::TenantId::generate(),
        user_id: Uuid::now_v7(),
        via: None,
        credential: Default::default(),
    };
    assert!(crate::derive::runs_for(&Request::testing(&user, None, None)));
    assert!(!crate::derive::runs_for(
        &Request::testing(&user, None, None).keeping_integrity()
    ));
    assert!(crate::derive::runs_for(&Request::platform(
        PlatformWriter::APPROVALS,
        None,
        None
    )));
    for writer in [
        PlatformWriter::MIGRATE,
        PlatformWriter::PACKAGE_INSTALL,
        PlatformWriter::BULK_JOBS,
        PlatformWriter::DEFINITIONS,
    ] {
        assert!(
            !crate::derive::runs_for(&Request::platform(writer, None, None)),
            "{}",
            writer.label()
        );
    }
}
