#![allow(clippy::unwrap_used)]

use serde_json::json;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use uuid::Uuid;

use super::*;
use crate::actor::Actor;
use crate::pipeline::Request;
use crate::testing::{Fixture, begin, body, count};

fn id(record: &Record) -> Uuid {
    Uuid::parse_str(record["id"].as_str().unwrap()).unwrap()
}

struct Access(bool);

impl RecordAccess for Access {
    fn can_read(&self, _: &Collection, _: Uuid) -> bool {
        self.0
    }
}

const ALL: Window = Window { size: 1000, skip: 0 };

async fn every(
    tx: &mut Tx<'_, '_>,
    collection: &Collection,
    record: Uuid,
    access: &dyn RecordAccess,
) -> Result<Vec<Version>, WriteError> {
    list(tx, collection, record, ALL, access).await.map(|(found, _)| found)
}

/// R31: a snapshot holds the tracked attributes: no server-only value, no audit field.
#[sqlx::test(migrations = false)]
async fn snapshot_without_server_only(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let a = f
        .create(&Actor::MIGRATE, "tools", json!({"name": "a", "secret": "s"}))
        .await
        .unwrap();
    let db = f.tdb.db();
    let mut tx = begin(&db, f.tenant).await;
    let versions = every(
        &mut Tx::Tenant(&mut tx),
        f.collection("tools"),
        id(&a.record),
        &Access(true),
    )
    .await
    .unwrap();
    let [version] = versions.try_into().unwrap();
    // Sorted: a JSON object's key order depends on serde_json's `preserve_order`, which a
    // dependency (cedar-policy) turns on in the workspace build.
    let mut keys: Vec<&str> = version.snapshot.keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        [
            "code",
            "createdAt",
            "createdBy",
            "id",
            "name",
            "serial",
            "size",
            "stamp",
            "updatedAt",
            "updatedBy"
        ],
        "the record after the change, without server-only fields"
    );
    assert_eq!(version.change_type, "CREATED");
    assert_eq!(version.changed_fields, ["name", "size"]);
}

/// R31, Q23: concurrent updates of one record are serialized by its row lock; the numbers
/// stay dense and unique without an advisory lock.
#[sqlx::test(migrations = false)]
async fn versions_serialized_per_record(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let a = f.create(&f.user(), "tools", json!({"name": "a"})).await.unwrap();
    let record = id(&a.record);
    let update = |size: i64| {
        let f = &f;
        async move { f.update(&f.user(), "tools", record, json!({"size": size})).await }
    };
    let results = futures::future::join_all((10..20).map(update)).await;
    assert!(results.iter().all(Result::is_ok), "{results:?}");
    let mut admin = f.tdb.admin().await;
    let numbers: Vec<i32> =
        sqlx::query_scalar("SELECT version_number FROM record_version WHERE record_id = $1 ORDER BY 1")
            .bind(record)
            .fetch_all(&mut admin)
            .await
            .unwrap();
    assert_eq!(numbers, (1..=11).collect::<Vec<i32>>());
}

/// C12: the version is written in the write's transaction.
#[sqlx::test(migrations = false)]
async fn version_in_same_transaction(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let db = f.tdb.db();
    let actor = f.user();
    let request = Request::testing(&actor, None, None);
    let mut tx = begin(&db, f.tenant).await;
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
    assert_eq!(written.version, Some(1));
    assert_eq!(
        count(&f.tdb, "SELECT count(*) FROM record_version").await,
        0,
        "not visible before commit"
    );
    f.finish(tx, Ok(written)).await.unwrap();
    assert_eq!(count(&f.tdb, "SELECT count(*) FROM record_version").await, 1);
}

/// C12: when the version cannot be written, the write fails.
#[sqlx::test(migrations = false)]
async fn version_failure_fails_write(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    f.tdb
        .run_as_platform(
            "ALTER TABLE record_version ADD CONSTRAINT refuse_versions CHECK (version_number < 0) NOT VALID",
        )
        .await;
    let error = f.create(&f.user(), "tools", json!({"name": "a"})).await.unwrap_err();
    assert_eq!(error.status(), 500, "{error}");
    assert_eq!(count(&f.tdb, "SELECT count(*) FROM tool").await, 0);
}

/// C15: history is readable only by a caller who may read the record; it outlives the record.
#[sqlx::test(migrations = false)]
async fn history_read_needs_record_read(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let user = f.user();
    let a = f.create(&user, "tools", json!({"name": "a"})).await.unwrap();
    let record = id(&a.record);
    f.update(&user, "tools", record, json!({"size": 7})).await.unwrap();
    let db = f.tdb.db();
    let tools = f.collection("tools");
    {
        let mut tx = begin(&db, f.tenant).await;
        let mut t = Tx::Tenant(&mut tx);
        assert_eq!(
            every(&mut t, tools, record, &Access(false)).await.unwrap_err().status(),
            404
        );
        let versions = every(&mut t, tools, record, &Access(true)).await.unwrap();
        assert_eq!(
            versions.iter().map(|v| v.version_number).collect::<Vec<_>>(),
            [2, 1],
            "newest first"
        );
        let changes = diff(&mut t, tools, record, 1, None, &Access(true)).await.unwrap();
        assert_eq!(
            changes,
            [Change {
                field: "size".into(),
                from: json!(3),
                to: json!(7)
            }]
        );
    }
    f.delete(&user, "tools", record, false).await.unwrap();
    let mut tx = begin(&db, f.tenant).await;
    let mut t = Tx::Tenant(&mut tx);
    let versions = every(&mut t, tools, record, &Access(true)).await.unwrap();
    assert_eq!(versions.len(), 3, "history outlives the record");
    assert_eq!(versions[0].change_type, "DELETED");
    assert_eq!(
        diff(&mut t, tools, record, 1, None, &Access(true))
            .await
            .unwrap_err()
            .status(),
        404,
        "no current record to diff against"
    );
}

/// `tools` with `field` now server-only, as a later definition has it.
fn now_server_only(f: &Fixture, field: &str) -> Collection {
    let mut collection = f.collection("tools").clone();
    for candidate in &mut collection.fields {
        if candidate.spec.name == field {
            candidate.spec.server_only = true;
        }
    }
    collection
}

/// Spec p2/21 R6: a snapshot written before a field became server-only is projected at read.
#[sqlx::test(migrations = false)]
async fn a_snapshot_is_projected_at_read(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let a = f
        .create(&Actor::MIGRATE, "tools", json!({"name": "a", "size": 3}))
        .await
        .unwrap();
    let db = f.tdb.db();
    let mut tx = begin(&db, f.tenant).await;
    let versions = every(
        &mut Tx::Tenant(&mut tx),
        &now_server_only(&f, "size"),
        id(&a.record),
        &Access(true),
    )
    .await
    .unwrap();
    let [version] = versions.try_into().unwrap();
    assert!(!version.snapshot.contains_key("size"), "{:?}", version.snapshot);
    assert_eq!(version.snapshot["name"], "a");
}

/// Spec p2/21 R6: a diff of a now server-only field shows no change of it.
#[sqlx::test(migrations = false)]
async fn diff_of_a_now_server_only_field_is_empty(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let a = f
        .create(&Actor::MIGRATE, "tools", json!({"name": "a", "size": 3}))
        .await
        .unwrap();
    f.update(&Actor::MIGRATE, "tools", id(&a.record), json!({"size": 4}))
        .await
        .unwrap();
    let db = f.tdb.db();
    let mut tx = begin(&db, f.tenant).await;
    let changes = diff(
        &mut Tx::Tenant(&mut tx),
        &now_server_only(&f, "size"),
        id(&a.record),
        1,
        Some(2),
        &Access(true),
    )
    .await
    .unwrap();
    assert!(changes.is_empty(), "{changes:?}");
}

/// Spec p2/21 R12: a revert leaves a protected field as it is: it is in no revert body.
#[sqlx::test(migrations = false)]
async fn revert_writes_no_protected_field(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let mut collection = f.collection("tools").clone();
    for field in &mut collection.fields {
        if field.spec.name == "size" {
            field.spec.encrypted = true;
        }
    }
    assert!(revert_fields(&collection).all(|field| field.name() != "size"));
    let snapshot = json!({"name": "a", "size": 3});
    let body = revert_body(&collection, snapshot.as_object().unwrap());
    assert!(!body.contains_key("size"), "{body:?}");
}

/// Kn-dev spec p3/06 C11: a record tool's version says `WORKFLOW`, its actor, and the run that
/// wrote; any other write names no run.
#[sqlx::test(migrations = false)]
async fn workflow_rows_name_the_run(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let mut tracked = f.collection("tools").clone();
    tracked.identity = Some(core_model::CollectionIdentity {
        id: Uuid::now_v7(),
        track_history: true,
        fields: std::collections::BTreeMap::new(),
    });
    let collection_id = tracked.identity.as_ref().unwrap().id;
    let (record, actor, run) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
    let version = |source, flow_run| data::NewDataVersion {
        record_id: record,
        changed_via: None,
        change_type: ChangeType::Updated,
        snapshot: serde_json::Map::new(),
        changed_fields: Vec::new(),
        changed_by: Some(actor),
        source,
        flow_run,
        approval_request: None,
        bulk_job: None,
        module_changes: Vec::new(),
    };
    let db = f.tdb.db();
    let mut tx = begin(&db, f.tenant).await;
    let mut store = Tx::Tenant(&mut tx);
    data::write_data_version(&mut store, &tracked, version(ChangeSource::Workflow, Some(run)))
        .await
        .unwrap();
    data::write_data_version(&mut store, &tracked, version(ChangeSource::Api, None))
        .await
        .unwrap();
    let (versions, _) = data::list(&mut store, collection_id, record, ALL).await.unwrap();
    let [api, flow] = versions.try_into().unwrap();
    assert_eq!(
        (flow.change_source.as_str(), flow.changed_by, flow.flow_run),
        ("WORKFLOW", Some(actor), Some(run))
    );
    assert_eq!((api.change_source.as_str(), api.flow_run), ("API", None));
    tx.rollback().await.unwrap();

    // A metadata version names it too.
    let user = Actor::User {
        tenant_id: f.tenant,
        user_id: actor,
        via: None,
        credential: Default::default(),
    };
    let open = crate::Admissions::testing_open();
    let literal = std::collections::BTreeSet::new();
    let request = Request::workflow(&user, &open, None, run, "tools", &literal);
    let mut tx = begin(&db, f.tenant).await;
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
    let written = f.finish(tx, Ok(written)).await.unwrap();
    let mut tx = begin(&db, f.tenant).await;
    let versions = every(
        &mut Tx::Tenant(&mut tx),
        f.collection("tools"),
        id(&written.record),
        &Access(true),
    )
    .await
    .unwrap();
    let [version] = versions.try_into().unwrap();
    assert_eq!(
        (version.change_source.as_str(), version.changed_by, version.flow_run),
        ("WORKFLOW", Some(actor), Some(run))
    );
    tx.rollback().await.unwrap();
}

#[test]
fn change_source_calculation_is_allowed() {
    // Kn-dev spec p10/06 R10: a calculation run's result row is `CALCULATION` in history, and the
    // run's owner's bindings and rules run for it as for an API write.
    assert_eq!(ChangeSource::Calculation.as_str(), "CALCULATION");
    let owner = Actor::User {
        user_id: Uuid::now_v7(),
        tenant_id: kn_db::TenantId::from_uuid(Uuid::now_v7()).unwrap(),
        via: None,
        credential: None,
    };
    assert!(crate::extensions::runs_bindings(&owner, ChangeSource::Calculation));
}

#[test]
fn change_source_revalidation_is_allowed() {
    // Kn-dev spec p10/11 R39: a re-validation's re-pin is `REVALIDATION` in history, and the
    // caller's bindings and rules run for it as for an API write.
    assert_eq!(ChangeSource::Revalidation.as_str(), "REVALIDATION");
    let caller = Actor::User {
        user_id: Uuid::now_v7(),
        tenant_id: kn_db::TenantId::from_uuid(Uuid::now_v7()).unwrap(),
        via: None,
        credential: None,
    };
    assert!(crate::extensions::runs_bindings(&caller, ChangeSource::Revalidation));
}
