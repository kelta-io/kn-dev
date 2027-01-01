#![allow(clippy::unwrap_used)]

use std::sync::{Arc, Mutex};

use kn_db::testing::TestDatabase;
use serde_json::{Value, json};
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};

use super::*;
use crate::testing::{
    ENTRIES, GADGETS, TEST_FILES, TOOLS, count, database, emitter, events, install, profiles_with, registry_of, tenant,
    tenant_with_status, test_registry, test_tiers, tiers_file,
};

/// One new row of `collection`, stored.
async fn create(tx: &mut Tx<'_, '_>, collection: &Collection, values: &Record) -> Result<Record, WriteError> {
    Ok(create_all(tx, collection, &[new_row(collection, values.clone())])
        .await?
        .remove(0)
        .after)
}

/// Runs the step's [`Loader::run`] and keeps its report lines.
async fn run(tdb: &TestDatabase, registry: Arc<SystemCollectionRegistry>) -> (Result<Report, Failures>, Vec<Value>) {
    let db = tdb.db();
    let loader = Loader::new(registry, emitter(&db).await);
    let lines = Arc::new(Mutex::new(Vec::new()));
    let sink = lines.clone();
    let out = move |line: &str| sink.lock().unwrap().push(serde_json::from_str::<Value>(line).unwrap());
    let result = loader.run(&db, &out).await;
    let lines = lines.lock().unwrap().clone();
    (result, lines)
}

fn actions(items: &[Item]) -> Vec<(String, String, &'static str)> {
    items
        .iter()
        .map(|i| {
            (
                i.collection.clone().or_else(|| i.resource.clone()).unwrap_or_default(),
                i.natural_key.clone(),
                i.action.as_str(),
            )
        })
        .collect()
}

fn tools_with(edit: impl FnOnce(&mut Value)) -> String {
    let mut tools: Value = serde_json::from_str(TOOLS).unwrap();
    edit(&mut tools);
    tools.to_string()
}

/// C26: every tenant gets its own definition rows; no row is shared and no policy shows one
/// tenant's rows to another.
#[sqlx::test(migrations = false)]
async fn install_gives_each_tenant_its_own_definition_rows(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = database(pool, connect).await;
    let registry = test_registry();
    let (a, b) = (tenant(&tdb, "acme").await, tenant(&tdb, "globex").await);
    install(&tdb.db(), registry.clone(), a).await;
    install(&tdb.db(), registry.clone(), b).await;

    let served = i64::try_from(registry.collections().len()).unwrap();
    for t in [a, b] {
        let sql = format!(
            "SELECT count(*) FROM collection WHERE tenant_id = '{}' AND active AND system_collection",
            t.as_uuid()
        );
        assert_eq!(count(&tdb, &sql).await, served);
    }
    assert_eq!(
        count(&tdb, "SELECT count(DISTINCT id) FROM collection").await,
        2 * served,
        "each tenant has its own ids"
    );
    assert_eq!(
        count(
            &tdb,
            "SELECT count(*) FROM pg_policies WHERE tablename IN ('collection', 'field', 'field_type', 'profile') \
             AND policyname <> 'tenant_isolation'"
        )
        .await,
        0,
        "no system_rows_read policy"
    );

    // Through a tenant transaction, a tenant reads only its own rows.
    let db = tdb.db();
    let mut tx = crate::testing::begin(&db, a).await;
    let collections = registry.get(COLLECTIONS).unwrap();
    let rows = store::list(&mut Tx::Tenant(&mut tx), collections).await.unwrap();
    assert_eq!(i64::try_from(rows.len()).unwrap(), served);
}

/// C6 (revised): the core field types are package records, installed into every tenant.
#[sqlx::test(migrations = false)]
async fn each_tenant_gets_its_own_core_entries(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = database(pool, connect).await;
    let registry = test_registry();
    let (a, b) = (tenant(&tdb, "acme").await, tenant(&tdb, "globex").await);
    install(&tdb.db(), registry.clone(), a).await;
    install(&tdb.db(), registry.clone(), b).await;
    let entries = i64::try_from(registry.catalog().entries().count()).unwrap();
    assert_eq!(count(&tdb, "SELECT count(*) FROM field_type").await, 2 * entries);

    let db = tdb.db();
    let mut tx = crate::testing::begin(&db, a).await;
    let field_types = registry.get(core_model::kernel::FIELD_TYPES).unwrap();
    let rows = store::list(&mut Tx::Tenant(&mut tx), field_types).await.unwrap();
    assert_eq!(
        i64::try_from(rows.len()).unwrap(),
        entries,
        "tenant A reads none of B's"
    );
    let provenance = format!(
        "SELECT count(*) FROM package_resource WHERE tenant_id = '{}' AND resource_type = 'field-types' \
         AND ownership = 'CREATED'",
        a.as_uuid()
    );
    assert_eq!(count(&tdb, &provenance).await, entries);
}

/// R21: the definition rows follow the projection.
#[sqlx::test(migrations = false)]
async fn definition_rows_follow_the_projection(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = database(pool, connect).await;
    let a = tenant(&tdb, "acme").await;
    install(&tdb.db(), test_registry(), a).await;
    let mut admin = tdb.admin().await;
    let row: (String, Option<String>, bool, i32, bool) = sqlx::query_as(
        "SELECT path, display_name, active, current_version, system_collection FROM collection WHERE name = 'tools'",
    )
    .fetch_one(&mut admin)
    .await
    .unwrap();
    assert_eq!(row, ("/api/tools".into(), Some("Tools".into()), true, 1, true));
    type FieldRow = (String, i32, bool, bool, bool, Option<String>, bool, Option<String>);
    let fields: Vec<FieldRow> = sqlx::query_as(
        "SELECT f.name, f.field_order, f.required, f.unique_constraint, f.indexed, f.default_value::text, f.immutable, \
                f.column_name \
         FROM field f JOIN collection c ON c.id = f.collection_id WHERE c.name = 'tools' ORDER BY f.field_order",
    )
    .fetch_all(&mut admin)
    .await
    .unwrap();
    let names: Vec<&str> = fields.iter().map(|f| f.0.as_str()).collect();
    assert_eq!(
        names,
        [
            "createdAt",
            "createdBy",
            "updatedAt",
            "updatedBy",
            "name",
            "code",
            "serial",
            "secret",
            "stamp",
            "size"
        ],
        "audit field rows first (R2)"
    );
    assert!(fields[1].4, "a reference is indexed");
    assert!(fields[4].2, "name is required");
    assert!(fields[4].4, "a unique field is indexed");
    assert!(fields[6].6, "serial is immutable");
    assert_eq!(fields[9].5.as_deref(), Some("3"));
    assert_eq!(fields[8].7.as_deref(), Some("stamp"));
    let reference: (Option<String>, bool, bool) = sqlx::query_as(
        "SELECT f.relationship_type, f.reference_collection_id = t.id, f.cascade_delete \
         FROM field f JOIN collection c ON c.id = f.collection_id \
         JOIN collection t ON t.tenant_id = f.tenant_id AND t.name = f.reference_target \
         WHERE c.name = 'fields' AND f.name = 'collectionId'",
    )
    .fetch_one(&mut admin)
    .await
    .unwrap();
    assert_eq!(reference, (Some("MASTER_DETAIL".into()), true, true));
    let constraints: Vec<String> = sqlx::query_scalar(
        "SELECT DISTINCT jsonb_object_keys(constraints) FROM field WHERE constraints IS NOT NULL ORDER BY 1",
    )
    .fetch_all(&mut admin)
    .await
    .unwrap();
    assert!(
        constraints.iter().all(|k| [
            "enumValues",
            "maxLength",
            "maxValue",
            "minLength",
            "minValue",
            "pattern"
        ]
        .contains(&k.as_str())),
        "{constraints:?}"
    );
}

/// Reconstruct a historical Next package install through the loader's create/history/outbox
/// paths. The registry intentionally only exposes today's kernel; this fixture projects one
/// earlier API name on its unchanged physical column, without modifying the installed rows
/// or their history after creation.
async fn historical_field_install(
    tdb: &TestDatabase,
    registry: Arc<SystemCollectionRegistry>,
    tenant: TenantId,
    collection_name: &str,
    current_name: &str,
    historical_name: &str,
) -> Uuid {
    let db = tdb.db();
    let loader = Loader::new(registry.clone(), emitter(&db).await);
    let mut tx = db.begin_platform("historical-package-fixture").await.unwrap();
    tx.security_metadata_exclusive(tenant).await.unwrap();
    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(0x6b6e_5f61_646d_696e_i64)
        .execute(tx.conn())
        .await
        .unwrap();
    let mut changed = Vec::new();
    let mut ids = BTreeMap::new();
    let mut historical_id = None;
    {
        let mut tx = Tx::PlatformFor(&mut tx, tenant);
        let collections = registry.get(COLLECTIONS).unwrap();
        let fields = registry.get(FIELDS).unwrap();
        for collection in registry.collections() {
            let row = create(&mut tx, collections, &collection_row(collection)).await.unwrap();
            let id = id_of(&row).unwrap();
            ids.insert(collection.name().to_owned(), id);
            changed.push(Changed {
                collection: COLLECTIONS.into(),
                id,
                before: None,
                after: row,
            });
        }
        for collection in registry.collections() {
            for (order, field) in collection.fields.iter().enumerate() {
                let mut wanted = field_row(ids[collection.name()], order, field, &ids);
                let historical = collection.name() == collection_name && field.name() == current_name;
                if historical {
                    wanted.insert("name".into(), json!(historical_name));
                }
                let row = create(&mut tx, fields, &wanted).await.unwrap();
                let id = id_of(&row).unwrap();
                if historical {
                    historical_id = Some(id);
                }
                changed.push(Changed {
                    collection: FIELDS.into(),
                    id,
                    before: None,
                    after: row,
                });
            }
        }
        loader
            .records(&mut tx, tenant, &mut Vec::new(), &mut changed)
            .await
            .unwrap();
    }
    let pending = loader
        .publish(&mut tx, tenant, &ids, changed, RowEvents::Each)
        .await
        .unwrap();
    Emitter::outbox(&emitter(&db).await)
        .commit_platform(tx, pending)
        .await
        .unwrap();
    historical_id.unwrap()
}

/// Upgrade the actual former Next kernel metadata shape: fields.type -> fields.fieldType,
/// retaining UUID, original history, audit values and a real foreign-key reference.
#[sqlx::test(migrations = false)]
async fn kernel_field_api_rename_preserves_identity_history_and_references(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let tdb = database(pool, connect).await;
    let tenant = tenant(&tdb, "upgrade").await;
    let registry = test_registry();
    let id = historical_field_install(&tdb, registry.clone(), tenant, FIELDS, "fieldType", "type").await;
    let db = tdb.db();
    let mut tx = db.begin_platform("historical-field-reference").await.unwrap();
    sqlx::query("UPDATE collection SET display_field_id = $1 WHERE tenant_id = $2 AND name = 'fields'")
        .bind(id)
        .bind(tenant.as_uuid())
        .execute(tx.conn())
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let mut admin = tdb.admin().await;
    let original: (Value, String) = sqlx::query_as(
        "SELECT v.snapshot, f.created_at::text FROM record_version v JOIN field f ON f.id = v.record_id \
         WHERE v.record_id = $1 AND v.version_number = 1",
    )
    .bind(id)
    .fetch_one(&mut admin)
    .await
    .unwrap();
    assert_eq!(original.0["name"], "type");
    let before_count = count(&tdb, "SELECT count(*) FROM field").await;
    let items = install(&db, registry.clone(), tenant).await;
    assert_eq!(actions(&items), [(FIELDS.into(), "fields.fieldType".into(), "UPDATE")]);
    let row: (Uuid, String, bool, bool, String) = sqlx::query_as(
        "SELECT f.id, f.name, f.active, c.display_field_id = f.id, f.created_at::text \
         FROM field f JOIN collection c ON c.id = f.collection_id \
         WHERE f.tenant_id = $1 AND c.name = 'fields' AND f.column_name = 'type'",
    )
    .bind(tenant.as_uuid())
    .fetch_one(&mut admin)
    .await
    .unwrap();
    assert_eq!(row, (id, "fieldType".into(), true, true, original.1));
    assert_eq!(count(&tdb, "SELECT count(*) FROM field").await, before_count);
    let versions: Vec<(i32, String, Value, Value)> = sqlx::query_as(
        "SELECT version_number, change_type, snapshot, changed_fields FROM record_version WHERE record_id = $1 ORDER BY version_number",
    ).bind(id).fetch_all(&mut admin).await.unwrap();
    assert_eq!(versions.len(), 2);
    assert_eq!(versions[0].2, original.0, "the historical snapshot is immutable");
    assert_eq!(versions[1].0, 2);
    assert_eq!(versions[1].1, "UPDATED");
    assert_eq!(versions[1].2["name"], "fieldType");
    assert_eq!(versions[1].3, json!(["name"]));
    let updates: Vec<_> = events(&tdb)
        .await
        .into_iter()
        .filter(|(_, event)| event["payload"]["recordId"] == id.to_string() && event["payload"]["version"] == 2)
        .collect();
    assert_eq!(updates.len(), 1, "one update event for the original field UUID");
    let version_count = count(&tdb, "SELECT count(*) FROM record_version").await;
    let event_count = events(&tdb).await.len();
    assert!(install(&db, registry, tenant).await.is_empty());
    assert_eq!(count(&tdb, "SELECT count(*) FROM record_version").await, version_count);
    assert_eq!(events(&tdb).await.len(), event_count, "second install is idempotent");
}

/// This is a generic canonical system-field rename, not a fields.fieldType special case.
#[sqlx::test(migrations = false)]
async fn package_field_api_rename_uses_unchanged_column(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = database(pool, connect).await;
    let tenant = tenant(&tdb, "upgrade").await;
    install(&tdb.db(), test_registry(), tenant).await;
    let mut admin = tdb.admin().await;
    let original: Uuid = sqlx::query_scalar(
        "SELECT f.id FROM field f JOIN collection c ON c.id = f.collection_id WHERE c.name = 'tools' AND f.name = 'code'",
    ).fetch_one(&mut admin).await.unwrap();
    let tools = tools_with(|tools| {
        tools["fields"][1]["name"] = json!("publicCode");
        tools["fields"][1]["column"] = json!("code");
        tools["immutableFields"] = json!(["publicCode"]);
    });
    let mut files = TEST_FILES.to_vec();
    files[0] = ("collections/tools.json", &tools);
    let registry = registry_of(&files, Vec::new());
    let items = install(&tdb.db(), registry.clone(), tenant).await;
    assert_eq!(actions(&items), [(FIELDS.into(), "tools.publicCode".into(), "UPDATE")]);
    let row: (Uuid, String, bool) = sqlx::query_as("SELECT id, name, active FROM field WHERE id = $1")
        .bind(original)
        .fetch_one(&mut admin)
        .await
        .unwrap();
    assert_eq!(row, (original, "publicCode".into(), true));
    assert!(install(&tdb.db(), registry, tenant).await.is_empty());
}

#[test]
fn api_rename_cannot_adopt_a_still_declared_fields_column() {
    let registry = test_registry();
    let tools = registry.get("tools").unwrap();
    let serial = tools.field("serial").unwrap();
    let rows = BTreeMap::from([("serial".into(), field_row(Uuid::nil(), 0, serial, &BTreeMap::new()))]);
    let mut proposed = tools.field("code").unwrap().clone();
    proposed.spec.name = "newCode".into();
    proposed.column = serial.column.clone();
    assert!(definition_field(tools, &proposed, &rows).is_err());
}

/// An existing canonical API name and a different row owning its column are ambiguous:
/// reject and roll back, instead of stealing identity, deactivating a row or deleting history.
#[sqlx::test(migrations = false)]
async fn conflicting_field_name_and_column_identities_reject_upgrade(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = database(pool, connect).await;
    let tenant = tenant(&tdb, "upgrade").await;
    let registry = test_registry();
    let historical = historical_field_install(&tdb, registry.clone(), tenant, FIELDS, "fieldType", "type").await;
    let db = tdb.db();
    let loader = Loader::new(registry.clone(), emitter(&db).await);
    let mut tx = db.begin_platform("conflicting-field-fixture").await.unwrap();
    let collection_id: Uuid = sqlx::query_scalar("SELECT id FROM collection WHERE tenant_id = $1 AND name = 'fields'")
        .bind(tenant.as_uuid())
        .fetch_one(tx.conn())
        .await
        .unwrap();
    let wanted = Record::from_iter([
        ("collectionId".into(), json!(collection_id)),
        ("name".into(), json!("fieldType")),
        ("fieldType".into(), json!("STRING")),
        ("columnName".into(), json!("different_column")),
        ("active".into(), json!(true)),
    ]);
    let row = create(
        &mut Tx::PlatformFor(&mut tx, tenant),
        registry.get(FIELDS).unwrap(),
        &wanted,
    )
    .await
    .unwrap();
    let conflicting = id_of(&row).unwrap();
    tx.commit().await.unwrap();
    let before_count = count(&tdb, "SELECT count(*) FROM field").await;
    let before_history = count(&tdb, "SELECT count(*) FROM record_version").await;
    let mut tx = db.begin_platform("package-install").await.unwrap();
    let error = loader.install(&mut tx, tenant, &mut Vec::new()).await.unwrap_err();
    assert!(
        error
            .to_string()
            .contains("conflicting API-name/physical-column identity"),
        "{error}"
    );
    tx.rollback().await.unwrap();
    assert_eq!(count(&tdb, "SELECT count(*) FROM field").await, before_count);
    assert_eq!(count(&tdb, "SELECT count(*) FROM record_version").await, before_history);
    let mut admin = tdb.admin().await;
    let rows: Vec<(Uuid, String, String, bool)> =
        sqlx::query_as("SELECT id, name, column_name, active FROM field WHERE id = ANY($1) ORDER BY name")
            .bind(vec![historical, conflicting])
            .fetch_all(&mut admin)
            .await
            .unwrap();
    assert_eq!(
        rows,
        [
            (conflicting, "fieldType".into(), "different_column".into(), true),
            (historical, "type".into(), "type".into(), true),
        ]
    );
}

/// C4: a changed attribute is updated, with one version and one `ConfigChanged` per changed
/// row; a removed field is deactivated.
#[sqlx::test(migrations = false)]
async fn updates_changed_attribute(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = database(pool, connect).await;
    let a = tenant(&tdb, "acme").await;
    install(&tdb.db(), test_registry(), a).await;
    let tools = tools_with(|t| {
        t["displayName"] = json!("Hand Tools");
        t["fields"][1]["validation"] = json!({"maxLength": 20});
    });
    let mut files = TEST_FILES.to_vec();
    files[0] = ("collections/tools.json", &tools);
    let items = install(&tdb.db(), registry_of(&files, Vec::new()), a).await;
    assert_eq!(
        actions(&items),
        [
            ("collections".into(), "tools".into(), "UPDATE"),
            ("fields".into(), "tools.code".into(), "UPDATE")
        ]
    );
    let mut admin = tdb.admin().await;
    let label: String = sqlx::query_scalar("SELECT display_name FROM collection WHERE name = 'tools'")
        .fetch_one(&mut admin)
        .await
        .unwrap();
    assert_eq!(label, "Hand Tools");
}

#[sqlx::test(migrations = false)]
async fn deactivates_removed_field(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = database(pool, connect).await;
    let a = tenant(&tdb, "acme").await;
    install(&tdb.db(), test_registry(), a).await;
    let tools = tools_with(|t| {
        t["fields"].as_array_mut().unwrap().retain(|f| f["name"] != "stamp");
    });
    let mut files = TEST_FILES.to_vec();
    files[0] = ("collections/tools.json", &tools);
    let items = install(&tdb.db(), registry_of(&files, Vec::new()), a).await;
    assert_eq!(
        actions(&items),
        [
            ("fields".into(), "tools.size".into(), "UPDATE"),
            ("fields".into(), "tools.stamp".into(), "DEACTIVATE")
        ],
        "size moved up one position (fieldOrder)"
    );
    assert_eq!(
        count(&tdb, "SELECT count(*) FROM field WHERE name = 'stamp' AND NOT active").await,
        1,
        "kept, inactive"
    );
}

/// C4: one version (SYSTEM, `changed_by` NULL) and one tenant `ConfigChanged` (`userId` null)
/// per changed row.
#[sqlx::test(migrations = false)]
async fn writes_version_and_event_per_changed_row(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = database(pool, connect).await;
    let a = tenant(&tdb, "acme").await;
    let items = install(&tdb.db(), test_registry(), a).await;
    let created = i64::try_from(items.len()).unwrap();
    assert_eq!(count(&tdb, "SELECT count(*) FROM record_version").await, created);
    assert_eq!(
        count(
            &tdb,
            "SELECT count(*) FROM record_version WHERE change_source = 'SYSTEM' AND changed_by IS NULL \
             AND change_type = 'CREATED'"
        )
        .await,
        created
    );
    let config: Vec<(String, Value)> = events(&tdb)
        .await
        .into_iter()
        .filter(|(s, _)| s.starts_with("kn.config."))
        .collect();
    assert_eq!(i64::try_from(config.len()).unwrap(), created + 1);
    let generations: Vec<_> = config
        .iter()
        .filter(|(subject, _)| subject.starts_with("kn.config.authz-generations.changed."))
        .collect();
    assert_eq!(
        generations.len(),
        1,
        "one matching revision notification per install transaction"
    );
    assert_eq!(generations[0].1["payload"]["version"], 1);
    assert_eq!(generations[0].1["payload"]["recordId"], a.as_uuid().to_string());
    assert_eq!(count(&tdb, "SELECT revision FROM authz_revision").await, 1);
    assert_eq!(
        config
            .iter()
            .filter(|(subject, _)| !subject.starts_with("kn.config.authz-generations.changed."))
            .count(),
        usize::try_from(created).unwrap(),
        "every changed row still has exactly one metadata event"
    );
    assert!(
        config
            .iter()
            .all(|(s, e)| s.ends_with(&a.as_uuid().to_string()) && e["userId"].is_null())
    );
    assert!(
        !events(&tdb).await.iter().any(|(s, _)| s.starts_with("kelta.record.")),
        "the loader emits no record events"
    );

    let tools = tools_with(|t| t["displayName"] = json!("Hand Tools"));
    let mut files = TEST_FILES.to_vec();
    files[0] = ("collections/tools.json", &tools);
    install(&tdb.db(), registry_of(&files, Vec::new()), a).await;
    assert_eq!(count(&tdb, "SELECT count(*) FROM record_version").await, created + 1);
    let after = events(&tdb).await;
    let generations: Vec<_> = after
        .iter()
        .filter(|(subject, _)| subject.starts_with("kn.config.authz-generations.changed."))
        .collect();
    assert_eq!(generations.len(), 2);
    assert_eq!(generations[1].1["payload"]["version"], 2);
    assert_eq!(count(&tdb, "SELECT revision FROM authz_revision").await, 2);
    assert_eq!(
        after.len(),
        usize::try_from(created + 3).unwrap(),
        "two complete installs: row events plus one revision per transaction"
    );
    let (subject, last) = after
        .iter()
        .rev()
        .find(|(subject, _)| subject.starts_with("kn.config.collections.changed."))
        .unwrap();
    assert!(subject.starts_with("kn.config.collections.changed."), "{subject}");
    assert_eq!(last["payload"]["changedFields"], json!(["displayName"]));
    assert_eq!(last["payload"]["version"], json!(2));
}

/// R22: nothing is deleted: a collection the package drops is deactivated and reported, a
/// record it drops stays.
#[sqlx::test(migrations = false)]
async fn apply_never_deletes(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = database(pool, connect).await;
    let a = tenant(&tdb, "acme").await;
    install(&tdb.db(), test_registry(), a).await;
    let rows = count(&tdb, "SELECT count(*) FROM collection").await;
    let fields = count(&tdb, "SELECT count(*) FROM field").await;
    let profiles = profiles_with(|records| records.retain(|r| r["name"] != "Standard User"));
    let registry = registry_of(
        &[
            ("collections/gadgets.json", GADGETS),
            ("collections/entries.json", ENTRIES),
            ("records/profiles.json", &profiles),
        ],
        Vec::new(),
    );
    let items = install(&tdb.db(), registry, a).await;
    let (grants, others): (Vec<_>, Vec<_>) = actions(&items)
        .into_iter()
        .partition(|(collection, _, _)| collection == "profile-system-permissions");
    assert_eq!(
        others,
        [
            ("collections".into(), "tools".into(), "ORPHANED"),
            ("profiles".into(), "Standard User".into(), "ORPHANED")
        ]
    );
    // The dropped profile's grants are orphaned with it (spec p1/06 X1).
    assert_eq!(
        grants.len(),
        8,
        "its held rows (spec p2/04 R3; kn-dev specs p6/12 C34: GENERATE_DOCUMENTS, p6/17: START_FORM_DOCUMENTS, \
         p11/01 R45: CREATE_REPORTS, p11/02 R21: SHARE_REPORTS, p11/05 R17: EXPORT_REPORTS)"
    );
    assert!(
        grants
            .iter()
            .all(|(_, key, action)| key.starts_with("Standard User:") && *action == "ORPHANED")
    );
    assert_eq!(count(&tdb, "SELECT count(*) FROM collection").await, rows);
    assert_eq!(count(&tdb, "SELECT count(*) FROM field").await, fields);
    assert_eq!(
        count(
            &tdb,
            "SELECT count(*) FROM collection WHERE name = 'tools' AND NOT active"
        )
        .await,
        1
    );
    assert_eq!(
        count(&tdb, "SELECT count(*) FROM profile WHERE name = 'Standard User'").await,
        1
    );
}

/// C30: `migrate` installs the tenants whose install is behind, skips the others, and writes
/// `package_state`; a second run writes nothing and reports nothing.
#[sqlx::test(migrations = false)]
async fn skips_current_tenants(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = database(pool, connect).await;
    let registry = test_registry();
    let a = tenant(&tdb, "acme").await;
    install(&tdb.db(), registry.clone(), a).await;
    let b = tenant(&tdb, "globex").await;
    let (report, lines) = run(&tdb, registry.clone()).await;
    let report = report.unwrap();
    assert_eq!(
        report.tenants,
        TenantCounts {
            installed: 1,
            skipped: 1,
            failed: 0
        }
    );
    assert!(report.items.iter().all(|i| i.tenant == Some(b.as_uuid())));
    assert_eq!(lines.last().unwrap()["kind"], "summary");
    assert!(lines.iter().all(|l| l["step"] == STEP));
    assert_eq!(
        count(&tdb, "SELECT count(*) FROM package_state WHERE package_key = 'core'").await,
        1
    );
}

/// C30, C4: on an up-to-date database the step reads `package_install` and writes nothing: no
/// row, version or event, an empty item list and a summary of zeros.
#[sqlx::test(migrations = false)]
async fn second_run_reads_only_package_install(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = database(pool, connect).await;
    let registry = registry_of(
        &[
            TEST_FILES,
            &[("platform/test-tiers.json", tiers_file(&[("FREE", "Free")]).as_str())],
        ]
        .concat(),
        vec![test_tiers()],
    );
    tenant(&tdb, "acme").await;
    tenant(&tdb, "globex").await;
    run(&tdb, registry.clone()).await.0.unwrap();
    let before = written(&tdb).await;
    let (report, _) = run(&tdb, registry).await;
    let report = report.unwrap();
    assert_eq!(report.items, Vec::new());
    assert_eq!(
        report.tenants,
        TenantCounts {
            installed: 0,
            skipped: 2,
            failed: 0
        }
    );
    insta::assert_snapshot!(report.lines().join("\n"));
    assert_eq!(written(&tdb).await, before, "no row, version or event written");
}

/// What a run may write: row counts, the latest `updated_at` of every table the step writes,
/// and the outbox sequences.
async fn written(tdb: &TestDatabase) -> String {
    let mut admin = tdb.admin().await;
    let mut parts = Vec::new();
    for table in [
        "collection",
        "field",
        "profile",
        "field_type",
        "record_version",
        "package_resource",
        "package_install",
        "package_state",
        "package_platform_resource",
        "test_tier",
    ] {
        let column = if table == "record_version" {
            "created_at"
        } else {
            "updated_at"
        };
        let sql = format!("SELECT count(*)::text || ' ' || coalesce(max({column})::text, '-') FROM {table}");
        let part: String = sqlx::QueryBuilder::<sqlx::Postgres>::new(sql)
            .build_query_scalar()
            .fetch_one(&mut admin)
            .await
            .unwrap();
        parts.push(format!("{table}: {part}"));
    }
    for sequence in ["outbox_seq_seq", "platform_outbox_seq_seq"] {
        let sql = format!("SELECT last_value::text || ' ' || is_called::text FROM {sequence}");
        let part: String = sqlx::QueryBuilder::<sqlx::Postgres>::new(sql)
            .build_query_scalar()
            .fetch_one(&mut admin)
            .await
            .unwrap();
        parts.push(format!("{sequence}: {part}"));
    }
    parts.join("\n")
}

/// C30: a tenant whose install fails is rolled back alone; `package_state` waits until every
/// tenant succeeded.
#[sqlx::test(migrations = false)]
async fn one_tenant_failure_rolls_back_only_that_tenant(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = database(pool, connect).await;
    let registry = test_registry();
    let a = tenant(&tdb, "acme").await;
    let b = tenant(&tdb, "globex").await;
    tdb.run_as_platform(&format!(
        "ALTER TABLE profile ADD CONSTRAINT refuse_one_tenant CHECK (tenant_id <> '{}')",
        b.as_uuid()
    ))
    .await;
    let (result, lines) = run(&tdb, registry.clone()).await;
    let failures = result.unwrap_err();
    assert!(
        failures.iter().any(|f| f.contains(&b.as_uuid().to_string())),
        "{failures}"
    );
    let failed: Vec<&Value> = lines.iter().filter(|l| l["action"] == "FAILED").collect();
    assert_eq!(failed.len(), 1);
    assert_eq!(failed[0]["tenant"], json!(b.as_uuid()));
    assert!(
        lines
            .iter()
            .filter(|l| l["kind"] == "item")
            .all(|l| l["tenant"] == json!(a.as_uuid()) || l["action"] == "FAILED")
    );
    let summary = lines.last().unwrap();
    assert_eq!(summary["tenants"], json!({"installed": 1, "skipped": 0, "failed": 1}));
    for (t, n) in [(a, 1), (b, 0)] {
        let sql = format!(
            "SELECT count(*) FROM package_install WHERE tenant_id = '{}'",
            t.as_uuid()
        );
        assert_eq!(count(&tdb, &sql).await, n);
        let sql = format!("SELECT count(*) FROM collection WHERE tenant_id = '{}'", t.as_uuid());
        assert_eq!(count(&tdb, &sql).await > 0, n == 1);
    }
    assert_eq!(count(&tdb, "SELECT count(*) FROM package_state").await, 0);
}

#[sqlx::test(migrations = false)]
async fn package_state_written_only_when_all_succeed(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = database(pool, connect).await;
    let registry = test_registry();
    tenant(&tdb, "acme").await;
    let b = tenant(&tdb, "globex").await;
    tdb.run_as_platform(&format!(
        "ALTER TABLE profile ADD CONSTRAINT refuse_one_tenant CHECK (tenant_id <> '{}')",
        b.as_uuid()
    ))
    .await;
    assert!(run(&tdb, registry.clone()).await.0.is_err());
    assert_eq!(count(&tdb, "SELECT count(*) FROM package_state").await, 0);
    tdb.run_as_platform("ALTER TABLE profile DROP CONSTRAINT refuse_one_tenant")
        .await;
    let report = run(&tdb, registry.clone()).await.0.unwrap();
    assert_eq!(
        report.tenants,
        TenantCounts {
            installed: 1,
            skipped: 1,
            failed: 0
        }
    );
    let hash: String = {
        let mut admin = tdb.admin().await;
        sqlx::query_scalar("SELECT package_hash FROM package_state WHERE package_key = 'core'")
            .fetch_one(&mut admin)
            .await
            .unwrap()
    };
    assert_eq!(hash, registry.package().hash);
}

#[sqlx::test(migrations = false)]
async fn skips_decommissioned_tenants(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = database(pool, connect).await;
    tenant(&tdb, "acme").await;
    let gone = tenant_with_status(&tdb, "globex", "DECOMMISSIONED").await;
    let report = run(&tdb, test_registry()).await.0.unwrap();
    assert_eq!(
        report.tenants,
        TenantCounts {
            installed: 1,
            skipped: 0,
            failed: 0
        }
    );
    let sql = format!("SELECT count(*) FROM collection WHERE tenant_id = '{}'", gone.as_uuid());
    assert_eq!(count(&tdb, &sql).await, 0);
}

/// C10, check 8: a missing column fails `migrate` before any tenant is touched.
#[sqlx::test(migrations = false)]
async fn migrate_fails_on_missing_column(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = database(pool, connect).await;
    tenant(&tdb, "acme").await;
    tdb.run_as_platform("ALTER TABLE tool DROP COLUMN serial; ALTER TABLE tool ALTER COLUMN size TYPE bigint")
        .await;
    let failures = run(&tdb, test_registry()).await.0.unwrap_err();
    assert_eq!(
        failures.iter().collect::<Vec<_>>(),
        [
            "collection tools: field serial: column tool.serial does not exist",
            "collection tools: field size: column tool.size is bigint, the field type INTEGER needs integer",
        ]
    );
    assert_eq!(count(&tdb, "SELECT count(*) FROM collection").await, 0);
}

/// C33: platform content is applied once per deployment, not per tenant, with provenance and
/// one platform event per row.
#[sqlx::test(migrations = false)]
async fn platform_content_applied_once_per_deployment(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = database(pool, connect).await;
    tenant(&tdb, "acme").await;
    tenant(&tdb, "globex").await;
    let tiers = tiers_file(&[("FREE", "Free"), ("PRO", "Professional")]);
    let registry = registry_of(
        &[TEST_FILES, &[("platform/test-tiers.json", tiers.as_str())]].concat(),
        vec![test_tiers()],
    );
    let (report, lines) = run(&tdb, registry.clone()).await;
    let report = report.unwrap();
    let platform: Vec<_> = report.items.iter().filter(|i| i.resource.is_some()).collect();
    assert_eq!(platform.len(), 2);
    assert!(
        platform
            .iter()
            .all(|i| i.action == Action::Create && i.tenant.is_none())
    );
    assert!(
        lines
            .iter()
            .any(|l| l["resource"] == "test-tiers" && l.get("tenant").is_none())
    );
    assert_eq!(count(&tdb, "SELECT count(*) FROM test_tier").await, 2);
    assert_eq!(
        count(
            &tdb,
            "SELECT count(*) FROM package_platform_resource WHERE state = 'CURRENT' AND package_key = 'core'"
        )
        .await,
        2
    );
    let (report, _) = run(&tdb, registry).await;
    assert_eq!(report.unwrap().items, Vec::new(), "KEEP gets no line");
}

#[sqlx::test(migrations = false)]
async fn platform_content_updates_changed_and_marks_orphans(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = database(pool, connect).await;
    let first = tiers_file(&[("FREE", "Free"), ("PRO", "Professional")]);
    let registry = registry_of(
        &[TEST_FILES, &[("platform/test-tiers.json", first.as_str())]].concat(),
        vec![test_tiers()],
    );
    run(&tdb, registry).await.0.unwrap();
    let second = tiers_file(&[("FREE", "Free forever")]);
    let registry = registry_of(
        &[TEST_FILES, &[("platform/test-tiers.json", second.as_str())]].concat(),
        vec![test_tiers()],
    );
    let report = run(&tdb, registry).await.0.unwrap();
    assert_eq!(
        actions(&report.items),
        [
            ("test-tiers".into(), "FREE".into(), "UPDATE"),
            ("test-tiers".into(), "PRO".into(), "ORPHANED")
        ]
    );
    let mut admin = tdb.admin().await;
    let label: String = sqlx::query_scalar("SELECT label FROM test_tier WHERE code = 'FREE'")
        .fetch_one(&mut admin)
        .await
        .unwrap();
    assert_eq!(label, "Free forever");
    assert_eq!(
        count(&tdb, "SELECT count(*) FROM test_tier WHERE code = 'PRO'").await,
        1,
        "never deleted"
    );
    assert_eq!(
        count(
            &tdb,
            "SELECT count(*) FROM package_platform_resource WHERE natural_key = 'PRO' AND state = 'ORPHANED'"
        )
        .await,
        1
    );
}

#[sqlx::test(migrations = false)]
async fn platform_row_without_own_provenance_fails(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = database(pool, connect).await;
    tenant(&tdb, "acme").await;
    tdb.run_as_platform(&format!(
        "INSERT INTO test_tier (id, code, label, updated_at) VALUES ('{}', 'FREE', 'Mine', now())",
        Uuid::now_v7()
    ))
    .await;
    let tiers = tiers_file(&[("FREE", "Free"), ("PRO", "Professional")]);
    let registry = registry_of(
        &[TEST_FILES, &[("platform/test-tiers.json", tiers.as_str())]].concat(),
        vec![test_tiers()],
    );
    let (result, lines) = run(&tdb, registry).await;
    let failures = result.unwrap_err();
    assert!(failures.iter().any(|f| f.contains("FREE")), "{failures}");
    assert_eq!(
        lines
            .iter()
            .filter(|l| l["kind"] == "item")
            .map(|l| l["action"].clone())
            .collect::<Vec<_>>(),
        [json!("FAILED")],
        "the resource rolled back: only its FAILED line"
    );
    assert_eq!(count(&tdb, "SELECT count(*) FROM test_tier").await, 1);
    assert_eq!(
        count(&tdb, "SELECT count(*) FROM package_install").await,
        0,
        "no tenant touched"
    );
}

#[sqlx::test(migrations = false)]
async fn platform_change_emits_one_platform_event(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = database(pool, connect).await;
    let tiers = tiers_file(&[("FREE", "Free")]);
    let registry = registry_of(
        &[TEST_FILES, &[("platform/test-tiers.json", tiers.as_str())]].concat(),
        vec![test_tiers()],
    );
    run(&tdb, registry).await.0.unwrap();
    let platform: Vec<(String, Value)> = events(&tdb)
        .await
        .into_iter()
        .filter(|(s, _)| s.starts_with("kn.config.test-tiers"))
        .collect();
    assert_eq!(platform.len(), 1);
    let (subject, envelope) = &platform[0];
    assert_eq!(subject, "kn.config.test-tiers.changed");
    assert!(envelope["tenantId"].is_null());
    assert_eq!(envelope["payload"]["change"], "created");
    assert!(envelope["payload"]["version"].is_null());
}

fn seed_tiers(rows: &[(&str, &str)]) -> String {
    let records: Vec<Value> = rows
        .iter()
        .map(|(code, label)| json!({"code": code, "label": label}))
        .collect();
    crate::testing::seed_file("test-tiers", Value::Array(records))
}

fn seed_registry(tiers: &str, values: Option<&str>) -> Arc<SystemCollectionRegistry> {
    let mut files: Vec<(&str, &str)> = TEST_FILES.to_vec();
    files.push(("platform/test-tiers.json", tiers));
    let mut resources = vec![test_tiers()];
    if let Some(values) = values {
        files.push(("platform/test-tier-values.json", values));
        resources.push(crate::testing::test_tier_values());
    }
    registry_of(&files, resources)
}

/// Spec p2/06 → Seed content: a seed row is created once, recorded `SEEDED`, with its event.
#[sqlx::test(migrations = false)]
async fn seed_content_created_once(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = database(pool, connect).await;
    let tiers = seed_tiers(&[("FREE", "Free"), ("PRO", "Professional")]);
    let report = run(&tdb, seed_registry(&tiers, None)).await.0.unwrap();
    assert_eq!(
        actions(&report.items),
        [
            ("test-tiers".into(), "FREE".into(), "CREATE"),
            ("test-tiers".into(), "PRO".into(), "CREATE")
        ]
    );
    assert_eq!(
        count(
            &tdb,
            "SELECT count(*) FROM package_platform_resource WHERE state = 'SEEDED'"
        )
        .await,
        2
    );
    let created = events(&tdb)
        .await
        .into_iter()
        .filter(|(s, _)| s == "kn.config.test-tiers.changed")
        .count();
    assert_eq!(created, 2);
    let report = run(&tdb, seed_registry(&tiers, None)).await.0.unwrap();
    assert_eq!(report.items, Vec::new(), "a second run keeps every row");
}

/// Spec p2/06 → Seed content: the operator owns a seeded row: a package change does not
/// update it, a deleted row stays deleted, and a row the package drops is not orphaned.
#[sqlx::test(migrations = false)]
async fn seed_content_never_updated_or_recreated(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = database(pool, connect).await;
    run(
        &tdb,
        seed_registry(&seed_tiers(&[("FREE", "Free"), ("PRO", "Professional")]), None),
    )
    .await
    .0
    .unwrap();
    tdb.run_as_platform(
        "UPDATE test_tier SET label = 'Operator label' WHERE code = 'FREE'; DELETE FROM test_tier WHERE code = 'PRO'",
    )
    .await;
    let changed = seed_tiers(&[("FREE", "Free forever"), ("PRO", "Pro again"), ("NEW", "New")]);
    let report = run(&tdb, seed_registry(&changed, None)).await.0.unwrap();
    assert_eq!(
        actions(&report.items),
        [("test-tiers".into(), "NEW".into(), "CREATE")],
        "only the new key is seeded"
    );
    let mut admin = tdb.admin().await;
    let label: String = sqlx::query_scalar("SELECT label FROM test_tier WHERE code = 'FREE'")
        .fetch_one(&mut admin)
        .await
        .unwrap();
    assert_eq!(label, "Operator label");
    assert_eq!(
        count(&tdb, "SELECT count(*) FROM test_tier WHERE code = 'PRO'").await,
        0
    );
    let dropped = run(&tdb, seed_registry(&seed_tiers(&[("FREE", "Free")]), None))
        .await
        .0
        .unwrap();
    assert_eq!(dropped.items, Vec::new(), "never orphaned");
    assert_eq!(
        count(
            &tdb,
            "SELECT count(*) FROM package_platform_resource WHERE state = 'ORPHANED'"
        )
        .await,
        0
    );
}

/// Spec p2/06 → Seed content: a seed value naming a tier that no longer exists is `SKIPPED`,
/// never an error; the others are created with the tier's id.
#[sqlx::test(migrations = false)]
async fn seed_value_of_missing_tier_skipped(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = database(pool, connect).await;
    let tiers = seed_tiers(&[("FREE", "Free"), ("PRO", "Professional")]);
    run(&tdb, seed_registry(&tiers, None)).await.0.unwrap();
    tdb.run_as_platform("DELETE FROM test_tier WHERE code = 'PRO'").await;
    let values = crate::testing::seed_file(
        "test-tier-values",
        json!([
            {"tier": "FREE", "name": "seats", "amount": 5},
            {"tier": "PRO", "name": "seats", "amount": 100}
        ]),
    );
    let (report, _) = run(&tdb, seed_registry(&tiers, Some(&values))).await;
    let report = report.unwrap();
    assert_eq!(
        actions(&report.items),
        [
            ("test-tier-values".into(), "FREE:seats".into(), "CREATE"),
            ("test-tier-values".into(), "PRO:seats".into(), "SKIPPED")
        ]
    );
    assert_eq!(
        count(
            &tdb,
            "SELECT count(*) FROM test_tier_value v JOIN test_tier t ON t.id = v.test_tier_id \
             WHERE t.code = 'FREE' AND v.amount = 5"
        )
        .await,
        1
    );
    let again = run(&tdb, seed_registry(&tiers, Some(&values))).await.0.unwrap();
    assert_eq!(
        actions(&again.items),
        [("test-tier-values".into(), "PRO:seats".into(), "SKIPPED")],
        "the created row is kept, keyed by its tier's code"
    );
}

fn module_registry(label: &str) -> Arc<SystemCollectionRegistry> {
    let base = test_registry();
    let rows = json!({"collection":"permissions","records":[
        {"name":"SEND_EMAIL","displayName":label,"description":"Send mail","category":"Email","setupGrade":false,"platformOnly":false,"dataActions":[]},
        {"name":"VIEW_EMAIL_LOG","displayName":"View email log","description":"Read mail log","category":"Email","setupGrade":false,"platformOnly":false,"dataActions":[]}
    ]}).to_string();
    let module = core_model::Package::parse(
        &[
            ("package.json", r#"{"formatVersion":1,"id":"kn-notify"}"#),
            ("records/permissions.json", &rows),
        ],
        &[],
        "0.1.0",
    )
    .unwrap();
    Arc::new(
        SystemCollectionRegistry::build_with_modules(
            base.package().clone(),
            vec![module],
            base.platform_resources()
                .map(|(resource, _)| resource.clone())
                .collect(),
            &[],
            core_model::registry::DEFAULT_REGEX_BACKTRACK_LIMIT,
        )
        .unwrap(),
    )
}

/// Module content is tenant-local, carries its own provenance, and uses the same sticky
/// override/deletion rule as Core content when an existing or newly provisioned tenant installs.
#[sqlx::test(migrations = false)]
async fn module_tenant_records_keep_provenance_and_overrides(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = database(pool, connect).await;
    let a = tenant(&tdb, "module-existing").await;
    install(&tdb.db(), test_registry(), a).await;
    let registry = module_registry("Send email");
    let (result, _) = run(&tdb, registry.clone()).await;
    assert!(result.is_ok(), "{result:?}");
    let b = tenant(&tdb, "module-new").await;
    install(&tdb.db(), registry, b).await;
    for tenant in [a, b] {
        assert_eq!(count(&tdb, &format!("SELECT count(*) FROM package_resource WHERE tenant_id = '{}' AND package_key = 'kn-notify' AND resource_type = 'permissions'", tenant.as_uuid())).await, 2);
        assert_eq!(
            count(
                &tdb,
                &format!(
                    "SELECT count(*) FROM package_install WHERE tenant_id = '{}' AND package_key = 'kn-notify'",
                    tenant.as_uuid()
                )
            )
            .await,
            1
        );
    }
    let db = tdb.db();
    let mut tx = db.begin_platform("test: tenant module override").await.unwrap();
    tx.security_metadata_exclusive(a).await.unwrap();
    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(0x6b6e_5f61_646d_696e_i64)
        .execute(tx.conn())
        .await
        .unwrap();
    sqlx::query("UPDATE permission SET display_name = 'Tenant choice' WHERE tenant_id=$1 AND name='SEND_EMAIL'")
        .bind(a.as_uuid())
        .execute(tx.conn())
        .await
        .unwrap();
    sqlx::query("DELETE FROM permission WHERE tenant_id=$1 AND name='VIEW_EMAIL_LOG'")
        .bind(a.as_uuid())
        .execute(tx.conn())
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let (result, _) = run(&tdb, module_registry("Send mail")).await;
    assert!(result.is_ok(), "{result:?}");
    assert_eq!(count(&tdb, &format!("SELECT count(*) FROM permission WHERE tenant_id = '{}' AND name = 'SEND_EMAIL' AND display_name = 'Tenant choice'", a.as_uuid())).await, 1);
    assert_eq!(
        count(
            &tdb,
            &format!(
                "SELECT count(*) FROM permission WHERE tenant_id = '{}' AND name = 'VIEW_EMAIL_LOG'",
                a.as_uuid()
            )
        )
        .await,
        0
    );
    assert_eq!(count(&tdb, &format!("SELECT count(*) FROM permission WHERE tenant_id = '{}' AND name = 'SEND_EMAIL' AND display_name = 'Send mail'", b.as_uuid())).await, 1);
}

/// Spec p2/18 → Seed change in kn-core: unlimited is the default, and no tier value hides a later
/// platform limit.
#[test]
fn api_calls_seed_has_a_null_default_and_no_tier_values() {
    let key = "quota.api-calls-per-day";
    let definitions: Value = serde_json::from_str(include_str!(
        "../../../../metadata/system/platform/setting-definitions.json"
    ))
    .unwrap();
    let definition = definitions["records"]
        .as_array()
        .unwrap()
        .iter()
        .find(|record| record["key"] == key)
        .unwrap();
    assert_eq!(definition["default"], Value::Null);
    let values: Value = serde_json::from_str(include_str!(
        "../../../../metadata/system/platform/setting-platform-values.json"
    ))
    .unwrap();
    assert!(
        values["records"]
            .as_array()
            .unwrap()
            .iter()
            .all(|record| record["key"] != key)
    );
}

/// Spec p2/18 → Guest budget: both daily guest budgets seed `null`, which closes guests, and only a
/// tenant holds one; the in-flight cap seeds 4 and has no `null`.
#[test]
fn guest_budgets_seed_null_on_tenant_scope_only() {
    let definitions: Value = serde_json::from_str(include_str!(
        "../../../../metadata/system/platform/setting-definitions.json"
    ))
    .unwrap();
    let find = |key: &str| {
        definitions["records"]
            .as_array()
            .unwrap()
            .iter()
            .find(|record| record["key"] == key)
            .unwrap()
            .clone()
    };
    for key in ["quota.guest-api-calls-per-day", "quota.guest-records-per-day"] {
        let definition = find(key);
        assert_eq!(definition["default"], Value::Null, "{key}");
        assert_eq!(definition["allowedScopes"], json!(["tenant"]), "{key}");
        assert_eq!(definition["protected"], json!(true), "{key}");
        assert_eq!(definition["schema"]["type"], json!(["integer", "null"]), "{key}");
    }
    let cap = find("quota.guest-max-concurrent");
    assert_eq!(cap["default"], json!(4));
    assert_eq!(cap["allowedScopes"], json!(["tenant"]));
    assert_eq!(cap["schema"]["type"], json!("integer"), "no null");
    let values: Value = serde_json::from_str(include_str!(
        "../../../../metadata/system/platform/setting-platform-values.json"
    ))
    .unwrap();
    assert!(
        values["records"]
            .as_array()
            .unwrap()
            .iter()
            .all(|record| !record["key"].as_str().unwrap().starts_with("quota.guest-"))
    );
}

/// Spec p2/33 R23: a package row that would take an enabled tenant row's URLs installs disabled,
/// the tenant's URL keeps working, and the next upgrade keeps it so.
#[sqlx::test(migrations = false)]
async fn package_route_collision_installs_disabled(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = database(pool, connect).await;
    let a = tenant(&tdb, "acme").await;
    install(&tdb.db(), test_registry(), a).await;
    let mut admin = tdb.admin().await;
    sqlx::query(
        "INSERT INTO ui_route (id, tenant_id, name, path, area, chrome, target, enabled, updated_at) \
         VALUES (gen_random_uuid(), $1, 'tenant.reports', '/reports/:one', 'app', 'app', \
                 '{\"kind\":\"component\",\"ref\":\"shell.app-home\"}', true, now())",
    )
    .bind(a.as_uuid())
    .execute(&mut admin)
    .await
    .unwrap();
    let routes = json!({"collection": "ui-routes", "records": [{
        "name": "tools.reports", "path": "/reports/:other", "area": "app", "chrome": "app",
        "target": {"kind": "component", "ref": "shell.app-home"}, "enabled": true,
    }]})
    .to_string();
    let mut files = TEST_FILES.to_vec();
    files.push(("records/ui-routes.json", &routes));

    for _ in 0..2 {
        install(&tdb.db(), registry_of(&files, Vec::new()), a).await;
        let enabled: Vec<(String, bool)> =
            sqlx::query_as("SELECT name, enabled FROM ui_route WHERE path LIKE '/reports/%' ORDER BY name")
                .fetch_all(&mut admin)
                .await
                .unwrap();
        assert_eq!(
            enabled,
            [("tenant.reports".to_owned(), true), ("tools.reports".to_owned(), false)]
        );
    }
}

/// Spec p3/05 C1 (`core_packages::checks::a_changed_binding_set_is_refused`): a package update
/// that binds other properties of an installed credential type is refused; one that changes only
/// a description applies.
#[sqlx::test(migrations = false)]
async fn a_changed_binding_set_is_refused(pool: PgPoolOptions, connect: PgConnectOptions) {
    const PATH: &str = "records/credential-types.json";
    let tdb = database(pool, connect).await;
    let a = tenant(&tdb, "acme").await;
    install(&tdb.db(), test_registry(), a).await;
    let (_, core) = core_model::package::CORE_FILES
        .iter()
        .find(|(p, _)| *p == PATH)
        .unwrap();
    let edited = |edit: &dyn Fn(&mut Value)| {
        let mut file: Value = serde_json::from_str(core).unwrap();
        edit(&mut file["records"][0]["propertiesSchema"]["properties"]["repository"]);
        file.to_string()
    };
    let unbound = edited(&|repository| {
        repository.as_object_mut().unwrap().remove("x-kn-secret-binding");
    });
    let loader = Loader::new(registry_of(&[(PATH, &unbound)], Vec::new()), emitter(&tdb.db()).await);
    let db = tdb.db();
    let mut tx = db.begin_platform("package-install").await.unwrap();
    let error = loader.install(&mut tx, a, &mut Vec::new()).await.unwrap_err();
    tx.rollback().await.unwrap();
    let text = error.to_string();
    assert!(
        text.contains("github-token") && text.contains("binding properties"),
        "{text}"
    );
    let described = edited(&|repository| repository["description"] = json!("Another description."));
    let items = install(&tdb.db(), registry_of(&[(PATH, &described)], Vec::new()), a).await;
    let types: Vec<_> = actions(&items)
        .into_iter()
        .filter(|(collection, ..)| collection == "credential-types")
        .collect();
    assert_eq!(types, [("credential-types".into(), "github-token".into(), "UPDATE")]);
}

/// Kn-dev spec p3/05 B8: a package that drops a credential type orphans its row and never
/// deletes it, so a credential that names it keeps its type (and its secret its binding).
#[sqlx::test(migrations = false)]
async fn a_dropped_credential_type_is_orphaned_not_deleted(pool: PgPoolOptions, connect: PgConnectOptions) {
    const PATH: &str = "records/credential-types.json";
    let tdb = database(pool, connect).await;
    let a = tenant(&tdb, "acme").await;
    install(&tdb.db(), test_registry(), a).await;
    let empty = json!({"collection": "credential-types", "records": []}).to_string();
    let items = install(&tdb.db(), registry_of(&[(PATH, &empty)], Vec::new()), a).await;
    let types: Vec<_> = actions(&items)
        .into_iter()
        .filter(|(collection, ..)| collection == "credential-types")
        .collect();
    assert_eq!(
        types,
        [
            ("credential-types".into(), "api-key".into(), "ORPHANED"),
            ("credential-types".into(), "basic-auth".into(), "ORPHANED"),
            ("credential-types".into(), "bearer-token".into(), "ORPHANED"),
            ("credential-types".into(), "connector-webhook-secret".into(), "ORPHANED"),
            ("credential-types".into(), "github-token".into(), "ORPHANED"),
            (
                "credential-types".into(),
                "oauth2-client-credentials".into(),
                "ORPHANED"
            ),
            ("credential-types".into(), "webhook-secret".into(), "ORPHANED"),
        ]
    );
    assert_eq!(
        count(&tdb, "SELECT count(*) FROM credential_type WHERE key = 'github-token'").await,
        1
    );
}

const UI_ROUTES_FILE: &str = "records/ui-routes.json";
const SLOT_ROUTE: &str = "core.slot-assignments";

/// Core's routes as they were before kn-dev spec p8/38: the slot assignments screen in the hub.
fn routes_with_the_slot_screen() -> String {
    let (_, core) = core_model::package::CORE_FILES
        .iter()
        .find(|(path, _)| *path == UI_ROUTES_FILE)
        .unwrap();
    let mut file: Value = serde_json::from_str(core).unwrap();
    let row = file["records"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|row| row["name"] == SLOT_ROUTE)
        .unwrap();
    row["chrome"] = json!("setup");
    row["target"] = json!({"kind": "view", "ref": SLOT_ROUTE, "params": {"slots": true}});
    row["description"] = json!("Which view or component renders in each slot, per collection and profile.");
    row["icon"] = json!("blocks");
    row["setupCategory"] = json!("userInterface");
    row["sortOrder"] = json!(41);
    file.to_string()
}

/// Kn-dev spec p8/38 R16, R17: an upgrade turns the old screen's route into a redirect outside the
/// hub, except where the tenant edited the route; the screen's view stays in both.
#[sqlx::test(migrations = false)]
async fn an_edited_slot_assignments_route_is_kept(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = database(pool, connect).await;
    let (edited, plain) = (tenant(&tdb, "acme").await, tenant(&tdb, "globex").await);
    let before = routes_with_the_slot_screen();
    for t in [edited, plain] {
        install(&tdb.db(), registry_of(&[(UI_ROUTES_FILE, &before)], Vec::new()), t).await;
    }
    let mut admin = tdb.admin().await;
    sqlx::query("UPDATE ui_route SET title = 'Placements' WHERE tenant_id = $1 AND name = $2")
        .bind(edited.as_uuid())
        .bind(SLOT_ROUTE)
        .execute(&mut admin)
        .await
        .unwrap();

    for (t, action, expected) in [
        (
            edited,
            "KEEP_MODIFIED",
            (
                "view".to_owned(),
                SLOT_ROUTE.to_owned(),
                Some("userInterface".to_owned()),
            ),
        ),
        (
            plain,
            "UPDATE",
            ("redirect".to_owned(), "core.collections".to_owned(), None),
        ),
    ] {
        let items = install(&tdb.db(), registry_of(&[], Vec::new()), t).await;
        let routes: Vec<_> = actions(&items)
            .into_iter()
            .filter(|(collection, key, _)| collection == "ui-routes" && key == SLOT_ROUTE)
            .map(|(.., action)| action)
            .collect();
        assert_eq!(routes, [action]);
        let row: (String, String, Option<String>) = sqlx::query_as(
            "SELECT target->>'kind', target->>'ref', setup_category FROM ui_route WHERE tenant_id = $1 AND name = $2",
        )
        .bind(t.as_uuid())
        .bind(SLOT_ROUTE)
        .fetch_one(&mut admin)
        .await
        .unwrap();
        assert_eq!(row, expected);
        let view: bool =
            sqlx::query_scalar("SELECT published AND active FROM ui_view WHERE tenant_id = $1 AND name = $2")
                .bind(t.as_uuid())
                .bind(SLOT_ROUTE)
                .fetch_one(&mut admin)
                .await
                .unwrap();
        assert!(view, "the screen's view stays usable");
    }
}

/// Kn-dev spec p8/38 R19: the upgrade writes no stored assignment, so what members see stays.
#[sqlx::test(migrations = false)]
async fn the_upgrade_writes_no_slot_assignment(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = database(pool, connect).await;
    let a = tenant(&tdb, "acme").await;
    let before = routes_with_the_slot_screen();
    install(&tdb.db(), registry_of(&[(UI_ROUTES_FILE, &before)], Vec::new()), a).await;
    let mut admin = tdb.admin().await;
    sqlx::query(
        "INSERT INTO ui_slot_assignment (id, tenant_id, name, slot, area, collection, profile, target, sort_order, \
                active, updated_at) \
         SELECT gen_random_uuid(), $1, 'tenant.' || n, 'detail.page', 'app', 'orders', p, \
                jsonb_build_object('kind', 'view', 'ref', 'tenant.' || n), 0, on_, now() \
         FROM (VALUES ('everyone', NULL, true), ('sales', 'Sales', true), ('old', 'Support', false)) AS v (n, p, on_)",
    )
    .bind(a.as_uuid())
    .execute(&mut admin)
    .await
    .unwrap();
    const ROWS: &str = "SELECT to_jsonb(s) FROM ui_slot_assignment s ORDER BY name";
    let stored: Vec<Value> = sqlx::query_scalar(ROWS).fetch_all(&mut admin).await.unwrap();
    assert_eq!(stored.len(), 3);

    let items = install(&tdb.db(), registry_of(&[], Vec::new()), a).await;
    assert!(
        actions(&items)
            .iter()
            .any(|(_, key, action)| key == SLOT_ROUTE && *action == "UPDATE"),
        "the upgrade ran"
    );
    assert!(
        items
            .iter()
            .all(|item| item.collection.as_deref() != Some("ui-slot-assignments"))
    );
    let after: Vec<Value> = sqlx::query_scalar(ROWS).fetch_all(&mut admin).await.unwrap();
    assert_eq!(after, stored);
}
