//! Spec p2/21 Annex C: the operator commands against a database. Rows are written with the
//! ring's own `seal`, so a test can place a value under any key, or an altered one.

#![allow(clippy::unwrap_used)]

use std::sync::Arc;
use std::time::Duration;

use core_metadata::define;
use core_metadata::loader::Loader;
use core_metadata::store::Tx;
use core_metadata::{Actor, Pipeline, Request};
use core_outbox::Emitter;
use core_protection::{FieldKeys, KeyId, OpenFailure, claimed_kid};
use core_settings::TenantScopes;
use core_tenancy::provision::PROVISION_TX;
use core_tenancy::{NewTenant, Provisioner, TenantRegistry};
use kn_db::testing::TestDatabase;
use kn_db::{Db, TenantId, TenantScope};
use serde_json::{Value, json};
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};

use super::*;
use crate::tenancy::CoreSegments;
use crate::testing::migrated;

const PROVISIONING: Actor = Actor::Platform(core_metadata::PlatformWriter::TESTING);
const SLUG: &str = "tenant-a";
const COLLECTION: &str = "vault";

/// The ring of key `current` and keys `previous`, each key one repeated byte.
fn ring(current: u8, previous: &[u8]) -> FieldKeys {
    FieldKeys::new([current; 32], previous.iter().map(|byte| [*byte; 32]).collect()).unwrap()
}

fn kid(key: u8) -> String {
    KeyId::of(&[key; 32]).to_string()
}

fn id(n: u128) -> Uuid {
    Uuid::from_u128(n)
}

/// A tenant with collection [`COLLECTION`]: a secret, an encrypted string, an encrypted currency
/// with its companion, a required encrypted string and a plain string.
struct Fixture {
    tdb: TestDatabase,
    db: Db,
    pipeline: Pipeline,
    emitter: Emitter,
    base: FieldTypeCatalog,
    scope: TenantScope,
    tenant: Uuid,
    admin: Uuid,
}

impl Fixture {
    async fn new(pool: PgPoolOptions, connect: PgConnectOptions) -> Self {
        let tdb = migrated(pool, connect).await;
        let db = tdb.db();
        // The vault's platform rows include kn-notify's `smtp-login` (kn-dev spec p4/07 C27).
        crate::testing::with_kn_notify(&db).await;
        let tenants = TenantRegistry::new(db.clone());
        let settings = crate::settings::over(&db, &tenants);
        settings.load().await.unwrap();
        let registry = Arc::new(crate::wiring::registry().unwrap());
        let base = registry.catalog().clone();
        let emitter = crate::testing::emitter_on(&db).await;
        let hooks = crate::wiring::hooks(&registry, &settings, &crate::testing::grants_on(&db)).unwrap();
        let pipeline = Pipeline::new(registry.clone(), Arc::new(hooks), emitter.clone());
        let loader = Loader::new(registry.clone(), emitter.clone());
        let provisioner = Provisioner::new(
            pipeline.clone(),
            loader,
            settings.clone(),
            Arc::new(CoreSegments::new(None)),
        );
        let mut tx = db.begin_platform(PROVISION_TX).await.unwrap();
        let new = NewTenant {
            slug: SLUG.to_owned(),
            name: "Tenant A".to_owned(),
            edition: None,
            admin_email: "admin@tenant-a.example.com".to_owned(),
            admin_first_name: None,
            admin_last_name: None,
        };
        let done = provisioner.provision(&mut tx, &PROVISIONING, None, new).await.unwrap();
        let tenant = Uuid::parse_str(done.tenant["id"].as_str().unwrap()).unwrap();
        emitter.outbox().commit_platform(tx, done.pending).await.unwrap();
        let scope = tenants
            .scope(TenantId::from_uuid(tenant).unwrap())
            .await
            .unwrap()
            .unwrap();
        let fixture = Self {
            tdb,
            db,
            pipeline,
            emitter,
            base,
            scope,
            tenant,
            admin: done.admin_user_id,
        };
        fixture
            .define(
                COLLECTION,
                json!([
                    {"name": "token", "type": "STRING", "classification": "secret"},
                    {"name": "note", "type": "STRING", "encrypted": true},
                    {"name": "price", "type": "RATE", "encrypted": true},
                    {"name": "must", "type": "STRING", "encrypted": true, "required": true},
                    {"name": "plain", "type": "STRING"}
                ]),
            )
            .await;
        fixture
    }

    async fn define(&self, name: &str, fields: Value) {
        let actor = Actor::User {
            tenant_id: self.scope.id(),
            user_id: self.admin,
            via: None,
            credential: Default::default(),
        };
        let request = Request::testing(&actor, None, None);
        let attributes = json!({"name": name, "displayName": name, "fields": fields});
        let body = json!({"data": {"type": define::RESOURCE_TYPE, "attributes": attributes}});
        let mut tx = self
            .db
            .begin_tenant(&self.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
        let mut defined = define::define(&self.pipeline, &mut Tx::Tenant(&mut tx), &request, &body)
            .await
            .unwrap();
        let pending = std::mem::take(&mut defined.pending);
        self.emitter.outbox().commit(tx, pending).await.unwrap();
    }

    async fn columns(&self) -> Vec<Column> {
        let tenant = tenants(&self.db, Some(SLUG)).await.unwrap().remove(0);
        tenant_columns(&self.db, &tenant, &self.base).await.unwrap()
    }

    /// The own column of field `name` of `table`.
    async fn column_of(&self, table: &str, name: &str) -> Column {
        let columns = self.columns().await;
        let found = columns
            .iter()
            .find(|c| c.table == table && c.name == name && c.part.is_empty());
        found.unwrap().clone()
    }

    async fn column(&self, name: &str) -> Column {
        self.column_of(COLLECTION, name).await
    }

    /// The companion column of the collection's currency field.
    async fn companion(&self) -> Column {
        let columns = self.columns().await;
        let found = columns.iter().find(|c| c.name == "price" && !c.part.is_empty());
        found.unwrap().clone()
    }

    fn seal(&self, keys: &FieldKeys, column: &Column, record: Uuid, value: &Value) -> Vec<u8> {
        keys.seal(&column.slot(self.tenant, record), value).unwrap()
    }

    /// A row of `table` holding `values`.
    async fn insert(&self, table: &str, record: Uuid, values: &[(&Column, Vec<u8>)]) {
        let mut tx = self
            .db
            .begin_tenant(&self.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
        let names: String = values.iter().map(|(c, _)| format!(", {}", c.quoted())).collect();
        let mut query = QueryBuilder::<Postgres>::new(format!(
            "INSERT INTO {} (id, tenant_id, org_node_id, updated_at{names}) VALUES (",
            tx.user_table(table).unwrap().quoted()
        ));
        query.push_bind(record);
        query.push(", ");
        query.push_bind(self.tenant);
        // The tenant's root node, whose id is the tenant's (kn-dev spec p9/01).
        query.push(", ");
        query.push_bind(self.tenant);
        query.push(", '2020-01-02T03:04:05Z'");
        for (_, value) in values {
            query.push(", ");
            query.push_bind(value.clone());
        }
        query.push(")");
        query.build().execute(tx.conn()).await.unwrap();
        tx.commit().await.unwrap();
    }

    /// A row of [`COLLECTION`] holding `value`, sealed under `keys`, in `column`.
    async fn put(&self, keys: &FieldKeys, column: &Column, record: Uuid, value: &str) {
        let sealed = self.seal(keys, column, record, &json!(value));
        self.insert(COLLECTION, record, &[(column, sealed)]).await;
    }

    async fn stored(&self, column: &Column, record: Uuid) -> Option<Vec<u8>> {
        let mut tx = self
            .db
            .begin_tenant(&self.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
        let mut query = from_table(&tx, format!("SELECT t.{}", column.quoted()), column).unwrap();
        query.push(" AND t.id = ");
        query.push_bind(record);
        let value: Option<Vec<u8>> = query.build_query_scalar().fetch_one(tx.conn()).await.unwrap();
        tx.commit().await.unwrap();
        value
    }

    fn opened(&self, keys: &FieldKeys, column: &Column, record: Uuid, envelope: &[u8]) -> Value {
        match keys.open(&column.slot(self.tenant, record), envelope) {
            Ok(value) => value.expose().clone(),
            Err(failure) => panic!("the value did not open: {failure}"),
        }
    }

    async fn updated_at(&self, column: &Column, record: Uuid) -> String {
        let mut tx = self
            .db
            .begin_tenant(&self.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
        let mut query = from_table(&tx, "SELECT t.updated_at::text".to_owned(), column).unwrap();
        query.push(" AND t.id = ");
        query.push_bind(record);
        let value: String = query.build_query_scalar().fetch_one(tx.conn()).await.unwrap();
        tx.commit().await.unwrap();
        value
    }

    async fn rewrap(&self, keys: &FieldKeys, batch: i64) -> (Outcome, String) {
        let mut out = Vec::new();
        let current = keys.current().to_string();
        let outcome = rewrap(&self.db, &self.base, keys, &current, None, batch, &mut out)
            .await
            .unwrap();
        (outcome, String::from_utf8(out).unwrap())
    }

    async fn status(&self, keys: &FieldKeys) -> (Outcome, Vec<Value>) {
        let mut out = Vec::new();
        let outcome = status(&self.db, &self.base, keys, None, true, &mut out).await.unwrap();
        let lines = String::from_utf8(out).unwrap();
        let lines = lines.lines().map(|line| serde_json::from_str(line).unwrap()).collect();
        (outcome, lines)
    }

    async fn clear(&self, keys: &FieldKeys, target: Target<'_>) -> (Outcome, String) {
        let mut out = Vec::new();
        let outcome = clear(&self.db, &self.base, keys, SLUG, target, &mut out).await.unwrap();
        (outcome, String::from_utf8(out).unwrap())
    }

    /// Marks the tenant `DECOMMISSIONED`.
    async fn decommission(&self) {
        let mut admin = self.tdb.admin().await;
        sqlx::query("UPDATE tenant SET status = 'DECOMMISSIONED' WHERE id = $1")
            .bind(self.tenant)
            .execute(&mut admin)
            .await
            .unwrap();
    }

    async fn deactivate_field(&self, column: &Column) {
        let sql = format!("UPDATE field SET active = false WHERE id = '{}'", column.field);
        self.tdb.run_as_platform(&sql).await;
    }

    async fn deactivate_collection(&self, column: &Column) {
        let sql = format!(
            "UPDATE collection SET active = false WHERE id = '{}'",
            column.collection
        );
        self.tdb.run_as_platform(&sql).await;
    }

    /// Rows of the outbox and of the audit queue: everything a change could emit.
    async fn emitted(&self) -> (i64, i64) {
        let mut admin = self.tdb.admin().await;
        let outbox = sqlx::query_scalar("SELECT count(*) FROM outbox")
            .fetch_one(&mut admin)
            .await
            .unwrap();
        let audit = sqlx::query_scalar("SELECT count(*) FROM audit_queue.outbox")
            .fetch_one(&mut admin)
            .await
            .unwrap();
        (outbox, audit)
    }

    async fn current_version(&self, column: &Column) -> i64 {
        let mut admin = self.tdb.admin().await;
        sqlx::query_scalar("SELECT current_version::bigint FROM collection WHERE id = $1")
            .bind(column.collection)
            .fetch_one(&mut admin)
            .await
            .unwrap()
    }

    /// Returns once a statement of this database waits on a lock.
    async fn a_statement_waits(&self) {
        let mut admin = self.tdb.admin().await;
        for _ in 0..400 {
            let waiting: i64 = sqlx::query_scalar(
                "SELECT count(*) FROM pg_stat_activity \
                 WHERE datname = current_database() AND wait_event_type = 'Lock'",
            )
            .fetch_one(&mut admin)
            .await
            .unwrap();
            if waiting > 0 {
                return;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("no statement waited on the row's lock");
    }
}

async fn write_value(tx: &mut TenantTx<'_>, column: &Column, tenant: Uuid, record: Uuid, value: Vec<u8>) {
    let mut update = QueryBuilder::<Postgres>::new(format!(
        "UPDATE {} AS t SET {} = ",
        table(tx, column).unwrap(),
        column.quoted()
    ));
    update.push_bind(value);
    update.push(" WHERE t.tenant_id = ");
    update.push_bind(tenant);
    update.push(" AND t.id = ");
    update.push_bind(record);
    update.build().execute(tx.conn()).await.unwrap();
}

/// `envelope` with its last byte, part of the tag, altered.
fn altered(mut envelope: Vec<u8>) -> Vec<u8> {
    let last = envelope.len() - 1;
    envelope[last] ^= 1;
    envelope
}

fn target<'a>(column: &'a Column, record: Uuid) -> Target<'a> {
    Target {
        collection: column.collection,
        field: column.field,
        part: &column.part,
        record,
        unmatched_kid: None,
    }
}

#[sqlx::test(migrations = false)]
async fn rewrap_reseals_without_touching_updated_at_events_or_versions(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let (old, new) = (ring(1, &[]), ring(2, &[1]));
    let column = f.column("note").await;
    f.put(&old, &column, id(1), "kept").await;
    let before = f.stored(&column, id(1)).await.unwrap();
    let updated = f.updated_at(&column, id(1)).await;
    let emitted = f.emitted().await;
    let version = f.current_version(&column).await;

    let (outcome, out) = f.rewrap(&new, 500).await;

    assert_eq!(outcome, Outcome::Done, "{out}");
    assert!(out.contains("rows off the current key: 0"), "{out}");
    let after = f.stored(&column, id(1)).await.unwrap();
    assert_ne!(after, before);
    assert_eq!(claimed_kid(&after), Some(new.current()));
    assert_eq!(f.opened(&ring(2, &[]), &column, id(1), &after), json!("kept"));
    assert_eq!(f.updated_at(&column, id(1)).await, updated);
    assert_eq!(f.emitted().await, emitted);
    assert_eq!(f.current_version(&column).await, version);
    assert!(!out.contains("kept"), "{out}");

    let (outcome, _) = f.rewrap(&new, 500).await;
    assert_eq!(outcome, Outcome::Done);
    assert_eq!(
        f.stored(&column, id(1)).await.unwrap(),
        after,
        "a rerun has nothing to do"
    );
}

/// A walk that dies between batches, and one that dies inside a batch: the committed batches
/// stand, the rest is off the current key, and a rerun finishes.
#[sqlx::test(migrations = false)]
async fn rewrap_resumes_after_a_crash(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let (old, new) = (ring(1, &[]), ring(2, &[1]));
    let column = f.column("note").await;
    for n in 1..=3 {
        f.put(&old, &column, id(n), "kept").await;
    }
    let mut out = Vec::new();
    let mut tx =
        f.db.begin_tenant(&f.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let next = rewrap_batch(&mut tx, &new, &column, Uuid::nil(), 1, &mut out)
        .await
        .unwrap();
    assert_eq!(next, Some(id(1)));
    tx.commit().await.unwrap();
    let mut tx =
        f.db.begin_tenant(&f.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    rewrap_batch(&mut tx, &new, &column, id(1), 1, &mut out).await.unwrap();
    tx.rollback().await.unwrap();

    let kids = |record| f.stored(&column, id(record));
    assert_eq!(claimed_kid(&kids(1).await.unwrap()), Some(new.current()));
    assert_eq!(claimed_kid(&kids(2).await.unwrap()), Some(KeyId::of(&[1; 32])));
    assert_eq!(f.status(&new).await.0, Outcome::Remaining);

    let (outcome, _) = f.rewrap(&new, 1).await;
    assert_eq!(outcome, Outcome::Done);
    for n in 1..=3 {
        let value = f.stored(&column, id(n)).await.unwrap();
        assert_eq!(f.opened(&ring(2, &[]), &column, id(n), &value), json!("kept"));
    }
}

#[sqlx::test(migrations = false)]
async fn a_rerun_takes_a_row_locked_during_rewrap(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let (old, new) = (ring(1, &[]), ring(2, &[1]));
    let column = f.column("note").await;
    f.put(&old, &column, id(1), "locked").await;
    f.put(&old, &column, id(2), "free").await;

    let mut lock =
        f.db.begin_tenant(&f.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let mut query = from_table(&lock, "SELECT t.id".to_owned(), &column).unwrap();
    query.push(" AND t.id = ");
    query.push_bind(id(1));
    query.push(" FOR UPDATE");
    let _: Uuid = query.build_query_scalar().fetch_one(lock.conn()).await.unwrap();

    let (outcome, _) = f.rewrap(&new, 500).await;
    assert_eq!(outcome, Outcome::Remaining);
    let free = f.stored(&column, id(2)).await.unwrap();
    assert_eq!(claimed_kid(&free), Some(new.current()), "a lock does not stop the walk");
    lock.rollback().await.unwrap();

    let (outcome, _) = f.rewrap(&new, 500).await;
    assert_eq!(outcome, Outcome::Done);
    let locked = f.stored(&column, id(1)).await.unwrap();
    assert_eq!(claimed_kid(&locked), Some(new.current()));
}

/// `SKIP LOCKED` hides a locked row from the walk, never from the closing count.
#[sqlx::test(migrations = false)]
async fn rewrap_ends_with_an_unlocked_count(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let (old, new) = (ring(1, &[]), ring(2, &[1]));
    let column = f.column("note").await;
    f.put(&old, &column, id(1), "one").await;
    f.put(&old, &column, id(2), "two").await;

    let mut lock =
        f.db.begin_tenant(&f.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let mut query = from_table(&lock, "SELECT t.id".to_owned(), &column).unwrap();
    query.push(" FOR UPDATE");
    let _: Vec<Uuid> = query.build_query_scalar().fetch_all(lock.conn()).await.unwrap();

    let (outcome, out) = f.rewrap(&new, 500).await;
    lock.rollback().await.unwrap();
    assert_eq!(outcome, Outcome::Remaining);
    assert!(out.contains("rows off the current key: 2"), "{out}");
}

#[sqlx::test(migrations = false)]
async fn rewrap_passes_rows_it_cannot_open_and_reports_them(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let (old, new) = (ring(1, &[]), ring(2, &[1]));
    let column = f.column("note").await;
    let bad = altered(f.seal(&old, &column, id(1), &json!("lost")));
    f.insert(COLLECTION, id(1), &[(&column, bad.clone())]).await;
    for n in 2..=4 {
        f.put(&old, &column, id(n), "kept").await;
    }

    let (outcome, out) = f.rewrap(&new, 1).await;

    assert_eq!(outcome, Outcome::Remaining);
    assert!(out.contains("rows off the current key: 1"), "{out}");
    assert!(out.contains(&format!("record {}", id(1))), "{out}");
    assert_eq!(f.stored(&column, id(1)).await.unwrap(), bad, "left as it is");
    for n in 2..=4 {
        let value = f.stored(&column, id(n)).await.unwrap();
        assert_eq!(
            claimed_kid(&value),
            Some(new.current()),
            "a bad row starves no later one"
        );
    }
}

#[sqlx::test(migrations = false)]
async fn rewrap_covers_inactive_fields_and_companions(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    f.define("archive", json!([{"name": "old", "type": "STRING", "encrypted": true}]))
        .await;
    let (old, new) = (ring(1, &[]), ring(2, &[1]));
    let (note, price, companion) = (f.column("note").await, f.column("price").await, f.companion().await);
    let archived = f.column_of("archive", "old").await;
    let values = [
        (&note, f.seal(&old, &note, id(1), &json!("kept"))),
        (&price, f.seal(&old, &price, id(1), &json!("12.50"))),
        (&companion, f.seal(&old, &companion, id(1), &json!("EUR"))),
    ];
    f.insert(COLLECTION, id(1), &values).await;
    let sealed = f.seal(&old, &archived, id(2), &json!("kept"));
    f.insert("archive", id(2), &[(&archived, sealed)]).await;
    f.deactivate_field(&note).await;
    f.deactivate_collection(&archived).await;

    let (_, lines) = f.status(&new).await;
    let rows: i64 = lines.iter().map(|line| line["rows"].as_i64().unwrap()).sum();
    assert_eq!(rows, 4, "{lines:?}");

    let (outcome, out) = f.rewrap(&new, 500).await;

    assert_eq!(outcome, Outcome::Done, "{out}");
    let only_new = ring(2, &[]);
    for (column, record, value) in [
        (&note, id(1), json!("kept")),
        (&price, id(1), json!("12.50")),
        (&companion, id(1), json!("EUR")),
        (&archived, id(2), json!("kept")),
    ] {
        let stored = f.stored(column, record).await.unwrap();
        assert_eq!(f.opened(&only_new, column, record, &stored), value);
    }
}

#[sqlx::test(migrations = false)]
async fn rewrap_reports_each_row_with_its_reason(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let (old, new) = (ring(1, &[]), ring(2, &[1]));
    let column = f.column("note").await;
    let tag = altered(f.seal(&old, &column, id(1), &json!("lost")));
    let unknown = f.seal(&ring(3, &[]), &column, id(2), &json!("held elsewhere"));
    f.insert(COLLECTION, id(1), &[(&column, tag)]).await;
    f.insert(COLLECTION, id(2), &[(&column, unknown)]).await;
    f.insert(COLLECTION, id(3), &[(&column, b"short".to_vec())]).await;

    let (outcome, out) = f.rewrap(&new, 500).await;

    assert_eq!(outcome, Outcome::Remaining);
    for (record, reason) in [(1, "tag"), (2, "unknown-key"), (3, "malformed")] {
        let line = out
            .lines()
            .find(|line| line.contains(&format!("record {}", id(record))));
        let line = line.unwrap_or_else(|| panic!("no line for {record}: {out}"));
        assert!(line.ends_with(&format!("reason {reason}")), "{line}");
        assert!(line.contains(&column.field.to_string()), "{line}");
        assert!(line.contains("part ''"), "{line}");
    }
    assert!(out.contains("rows off the current key: 3"), "{out}");
    assert!(!out.contains("lost") && !out.contains("held elsewhere"), "{out}");
}

#[sqlx::test(migrations = false)]
async fn rewrap_refuses_a_kid_other_than_the_current_key(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let (old, new) = (ring(1, &[]), ring(2, &[1]));
    let column = f.column("note").await;
    f.put(&old, &column, id(1), "kept").await;
    let before = f.stored(&column, id(1)).await.unwrap();

    for to_kid in [kid(1), kid(3), "not-a-kid".to_owned(), String::new()] {
        let mut out = Vec::new();
        let outcome = rewrap(&f.db, &f.base, &new, &to_kid, None, 500, &mut out)
            .await
            .unwrap();
        assert_eq!(outcome, Outcome::Refused, "{to_kid}");
    }
    assert_eq!(f.stored(&column, id(1)).await.unwrap(), before);
}

#[sqlx::test(migrations = false)]
async fn commands_reach_a_decommissioned_tenant(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let (old, new) = (ring(1, &[]), ring(2, &[1]));
    let column = f.column("note").await;
    f.put(&old, &column, id(1), "kept").await;
    f.decommission().await;

    let (outcome, lines) = f.status(&new).await;
    assert_eq!(outcome, Outcome::Remaining);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(lines[0]["keyId"], json!(kid(1)));

    let (outcome, out) = f.rewrap(&new, 500).await;
    assert_eq!(outcome, Outcome::Done, "{out}");
    let stored = f.stored(&column, id(1)).await.unwrap();
    assert_eq!(claimed_kid(&stored), Some(new.current()));
}

#[sqlx::test(migrations = false)]
async fn status_exits_1_while_a_row_is_on_an_old_key(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let (old, new) = (ring(1, &[]), ring(2, &[1]));
    let column = f.column("note").await;
    f.put(&old, &column, id(1), "kept").await;
    f.put(&new, &column, id(2), "kept").await;

    let (outcome, lines) = f.status(&new).await;
    assert_eq!(outcome, Outcome::Remaining);
    assert_eq!(lines.len(), 2, "{lines:?}");
    for key in [kid(1), kid(2)] {
        let line = lines.iter().find(|line| line["keyId"] == json!(key)).unwrap();
        assert_eq!(line["known"], json!(true), "{line}");
        assert_eq!(line["rows"], json!(1), "{line}");
    }
    assert_eq!(lines[0]["tenantId"], json!(f.tenant));
    assert_eq!(lines[0]["collectionId"], json!(column.collection));
    assert_eq!(lines[0]["fieldId"], json!(column.field));
    assert_eq!(lines[0]["part"], json!(""));

    f.rewrap(&new, 500).await;
    let (outcome, lines) = f.status(&new).await;
    assert_eq!(outcome, Outcome::Done);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(lines[0]["rows"], json!(2));
}

#[sqlx::test(migrations = false)]
async fn status_shows_known_false_for_a_key_outside_the_ring(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let column = f.column("note").await;
    f.put(&ring(3, &[]), &column, id(1), "held elsewhere").await;

    let (outcome, lines) = f.status(&ring(2, &[1])).await;

    assert_eq!(outcome, Outcome::Remaining);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(lines[0]["keyId"], json!(kid(3)));
    assert_eq!(lines[0]["known"], json!(false));
}

#[sqlx::test(migrations = false)]
async fn status_shows_a_malformed_row_with_a_null_key_id(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let column = f.column("note").await;
    f.insert(COLLECTION, id(1), &[(&column, b"short".to_vec())]).await;

    let (outcome, lines) = f.status(&ring(2, &[])).await;

    assert_eq!(outcome, Outcome::Remaining);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(lines[0]["keyId"], Value::Null);
    assert_eq!(lines[0]["known"], json!(false));
    assert_eq!(lines[0]["rows"], json!(1));
}

/// Annex C → A wrong key: rows sealed under it while it was current come back, with the rows it
/// could not open, once the right key is current and the wrong one is in the ring.
#[sqlx::test(migrations = false)]
async fn recovery_from_a_wrong_key_loses_no_field_value(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let (right, wrong) = (ring(1, &[]), ring(9, &[]));
    let column = f.column("note").await;
    f.put(&right, &column, id(1), "before").await;
    f.put(&wrong, &column, id(2), "during").await;
    let before = f.stored(&column, id(1)).await.unwrap();
    let unread = wrong.open(&column.slot(f.tenant, id(1)), &before).err();
    assert_eq!(unread, Some(OpenFailure::UnknownKey));

    let recovering = ring(1, &[9]);
    let (outcome, out) = f.rewrap(&recovering, 500).await;

    assert_eq!(outcome, Outcome::Done, "{out}");
    for (record, value) in [(1, "before"), (2, "during")] {
        let stored = f.stored(&column, id(record)).await.unwrap();
        assert_eq!(f.opened(&right, &column, id(record), &stored), json!(value));
    }
}

#[sqlx::test(migrations = false)]
async fn key_id_matches_the_envelope_kid(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let keys = ring(1, &[]);
    let column = f.column("note").await;
    f.put(&keys, &column, id(1), "kept").await;

    let printed = KeyId::of(&[1; 32]).to_string();

    let stored = f.stored(&column, id(1)).await.unwrap();
    assert_eq!(claimed_kid(&stored).unwrap().to_string(), printed);
    let (outcome, lines) = f.status(&keys).await;
    assert_eq!(outcome, Outcome::Done);
    assert_eq!(lines[0]["keyId"], json!(printed));
}

/// The refusal is a constant, and stdout holds nothing: no id of the ring reaches the shell of an
/// operator who holds the wrong key.
#[sqlx::test(migrations = false)]
async fn a_rewrap_refusal_prints_no_kid(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let keys = ring(2, &[1]);
    let mut out = Vec::new();
    let outcome = rewrap(&f.db, &f.base, &keys, &kid(3), None, 500, &mut out)
        .await
        .unwrap();
    assert_eq!(outcome, Outcome::Refused);
    assert!(out.is_empty(), "{}", String::from_utf8_lossy(&out));
}

#[sqlx::test(migrations = false)]
async fn clear_refuses_a_value_that_opens(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let keys = ring(2, &[1]);
    let column = f.column("note").await;
    f.put(&ring(1, &[]), &column, id(1), "kept").await;
    f.put(&keys, &column, id(2), "kept").await;

    for record in [id(1), id(2)] {
        let (outcome, out) = f.clear(&keys, target(&column, record)).await;
        assert_eq!(outcome, Outcome::Remaining, "{out}");
        assert!(f.stored(&column, record).await.is_some());
    }
}

#[sqlx::test(migrations = false)]
async fn clear_refuses_a_plain_field(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let keys = ring(2, &[]);
    let column = f.column("note").await;
    f.insert(COLLECTION, id(1), &[(&column, b"short".to_vec())]).await;
    let mut admin = f.tdb.admin().await;
    let plain: Uuid = sqlx::query_scalar("SELECT id FROM field WHERE collection_id = $1 AND name = 'plain'")
        .bind(column.collection)
        .fetch_one(&mut admin)
        .await
        .unwrap();

    let (outcome, _) = f
        .clear(
            &keys,
            Target {
                field: plain,
                ..target(&column, id(1))
            },
        )
        .await;
    assert_eq!(outcome, Outcome::Refused);

    let (outcome, _) = f
        .clear(
            &keys,
            Target {
                part: "no-such-part",
                ..target(&column, id(1))
            },
        )
        .await;
    assert_eq!(outcome, Outcome::Refused);
    assert!(f.stored(&column, id(1)).await.is_some());
}

/// A repair holds the row while `clear` waits: `clear` judges the repaired value, which opens.
#[sqlx::test(migrations = false)]
async fn clear_loses_to_a_concurrent_write(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let keys = ring(2, &[]);
    let column = f.column("note").await;
    f.insert(COLLECTION, id(1), &[(&column, b"short".to_vec())]).await;
    let repaired = f.seal(&keys, &column, id(1), &json!("repaired"));

    let mut repair =
        f.db.begin_tenant(&f.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    write_value(&mut repair, &column, f.tenant, id(1), repaired.clone()).await;
    let (cleared, ()) = tokio::join!(f.clear(&keys, target(&column, id(1))), async {
        f.a_statement_waits().await;
        repair.commit().await.unwrap();
    });

    assert_eq!(cleared.0, Outcome::Remaining, "{}", cleared.1);
    assert_eq!(f.stored(&column, id(1)).await.unwrap(), repaired);
}

#[sqlx::test(migrations = false)]
async fn clear_needs_the_exact_unmatched_kid(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let keys = ring(2, &[1]);
    let column = f.column("note").await;
    f.put(&ring(3, &[]), &column, id(1), "held elsewhere").await;

    let (outcome, _) = f.clear(&keys, target(&column, id(1))).await;
    assert_eq!(outcome, Outcome::Remaining, "no kid named");
    for wrong in [kid(1), kid(2), kid(4), "not-a-kid".to_owned()] {
        let named = Target {
            unmatched_kid: Some(&wrong),
            ..target(&column, id(1))
        };
        let (outcome, _) = f.clear(&keys, named).await;
        assert_eq!(outcome, Outcome::Remaining, "{wrong}");
    }
    assert!(f.stored(&column, id(1)).await.is_some());

    let exact = kid(3);
    let named = Target {
        unmatched_kid: Some(&exact),
        ..target(&column, id(1))
    };
    let (outcome, out) = f.clear(&keys, named).await;
    assert_eq!(outcome, Outcome::Done, "{out}");
    assert_eq!(f.stored(&column, id(1)).await, None);
}

#[sqlx::test(migrations = false)]
async fn clear_reaches_a_decommissioned_tenant_and_an_inactive_field(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let keys = ring(2, &[]);
    let column = f.column("note").await;
    let bad = altered(f.seal(&keys, &column, id(1), &json!("lost")));
    f.insert(COLLECTION, id(1), &[(&column, bad)]).await;
    f.deactivate_field(&column).await;
    f.decommission().await;

    let (outcome, out) = f.clear(&keys, target(&column, id(1))).await;

    assert_eq!(outcome, Outcome::Done, "{out}");
    assert_eq!(f.stored(&column, id(1)).await, None);
    assert!(out.contains(&id(1).to_string()), "{out}");
    assert!(!out.contains("lost"), "{out}");
}

/// The column is nullable, so a required field clears too. Only that column changes, on no clock,
/// version or event.
#[sqlx::test(migrations = false)]
async fn clear_empties_a_required_field(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let keys = ring(2, &[]);
    let (must, note) = (f.column("must").await, f.column("note").await);
    let kept = f.seal(&keys, &note, id(1), &json!("kept"));
    f.insert(COLLECTION, id(1), &[(&must, b"short".to_vec()), (&note, kept.clone())])
        .await;
    let updated = f.updated_at(&must, id(1)).await;
    let emitted = f.emitted().await;
    let version = f.current_version(&must).await;

    let (outcome, out) = f.clear(&keys, target(&must, id(1))).await;

    assert_eq!(outcome, Outcome::Done, "{out}");
    assert_eq!(f.stored(&must, id(1)).await, None);
    assert_eq!(f.stored(&note, id(1)).await.unwrap(), kept);
    assert_eq!(f.updated_at(&must, id(1)).await, updated);
    assert_eq!(f.emitted().await, emitted);
    assert_eq!(f.current_version(&must).await, version);
}

/// Annex C → Ring: a previous key only opens, picked by `kid`; the current key seals.
#[sqlx::test(migrations = false)]
async fn a_ring_entry_reads_while_current_writes(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let (old, keys) = (ring(1, &[]), ring(2, &[1]));
    let column = f.column("note").await;
    f.put(&old, &column, id(1), "old").await;
    f.put(&keys, &column, id(2), "new").await;

    let stored = f.stored(&column, id(1)).await.unwrap();
    assert_eq!(claimed_kid(&stored), Some(KeyId::of(&[1; 32])));
    assert_eq!(f.opened(&keys, &column, id(1), &stored), json!("old"));
    let written = f.stored(&column, id(2)).await.unwrap();
    assert_eq!(claimed_kid(&written), Some(keys.current()));
    assert_eq!(f.opened(&keys, &column, id(2), &written), json!("new"));
    let unread = old.open(&column.slot(f.tenant, id(2)), &written).err();
    assert_eq!(unread, Some(OpenFailure::UnknownKey));
}

// ---- Spec p3/05 C6: the vault's rows ----

/// The credential `name` of type `github-token` (tenant) or `smtp-login` (platform), sealed
/// under `keys`: its id.
async fn vault_row(f: &Fixture, keys: &FieldKeys, platform: bool, name: &str, secret: &str) -> Uuid {
    let types = crate::vault::embedded_types();
    let credential = Uuid::now_v7();
    let (kind, properties, value) = if platform {
        (
            "smtp-login",
            json!({"host": "smtp.example.com", "username": "relay"}),
            json!({"password": secret}),
        )
    } else {
        (
            "github-token",
            json!({"apiBaseUrl": "https://api.github.com", "repository": "acme/site"}),
            json!({"token": secret}),
        )
    };
    let slot = core_vault::Slot {
        scope: if platform {
            core_protection::vault::VaultScope::Platform
        } else {
            core_protection::vault::VaultScope::Tenant(f.tenant)
        },
        credential,
        credential_type: kind,
        binding: types.get(kind).unwrap().binding_digest(&properties).unwrap(),
    };
    let sealed = core_vault::seal(keys, &slot, &kn_config::Secret::new(value), 16_384).unwrap();
    // The credential row by SQL; its secret through the vault's store, the only writer.
    if platform {
        f.tdb
            .run_as_platform(&format!(
                "INSERT INTO platform_credential (id, name, credential_type, properties, updated_at) \
                 VALUES ('{credential}', '{name}', '{kind}', '{properties}', now())"
            ))
            .await;
        let mut tx = f.db.begin_platform("test: vault row").await.unwrap();
        crate::vault::store::put_platform(&mut tx, credential, &sealed, None)
            .await
            .unwrap();
        tx.commit().await.unwrap();
    } else {
        f.tdb
            .run_as_platform(&format!(
                "INSERT INTO credential (id, tenant_id, name, credential_type, properties, updated_at) \
                 VALUES ('{credential}', '{tenant}', '{name}', '{kind}', '{properties}', now())",
                tenant = f.tenant
            ))
            .await;
        let mut tx =
            f.db.begin_tenant(&f.scope, kn_db::NodeBinding::root("test"))
                .await
                .unwrap();
        crate::vault::store::put(&mut Tx::Tenant(&mut tx), f.tenant, credential, &sealed, None)
            .await
            .unwrap();
        tx.commit().await.unwrap();
    }
    credential
}

/// The envelope and `secretUpdatedAt` of the vault row of `credential`, read through the store.
async fn vault_stored(f: &Fixture, platform: bool, credential: Uuid) -> Option<(Vec<u8>, Value)> {
    if platform {
        let mut tx = f.db.begin_platform("test: vault row").await.unwrap();
        let row = crate::vault::store::sealed_one(&mut Tx::Platform(&mut tx), credential)
            .await
            .unwrap();
        let computed = crate::vault::store::computed_platform(&mut tx, &[credential])
            .await
            .unwrap();
        tx.commit().await.unwrap();
        row.map(|row| (row.envelope, computed[&credential]["secretUpdatedAt"].clone()))
    } else {
        let mut tx =
            f.db.begin_tenant(&f.scope, kn_db::NodeBinding::root("test"))
                .await
                .unwrap();
        let row = crate::vault::store::sealed_one(&mut Tx::Tenant(&mut tx), credential)
            .await
            .unwrap();
        let computed = crate::vault::store::computed(&mut tx, &[credential]).await.unwrap();
        tx.commit().await.unwrap();
        row.map(|row| (row.envelope, computed[&credential]["secretUpdatedAt"].clone()))
    }
}

fn vault_opened(keys: &FieldKeys, f: &Fixture, platform: bool, credential: Uuid, envelope: &[u8]) -> Value {
    let types = crate::vault::embedded_types();
    let (kind, properties) = if platform {
        ("smtp-login", json!({"host": "smtp.example.com", "username": "relay"}))
    } else {
        (
            "github-token",
            json!({"apiBaseUrl": "https://api.github.com", "repository": "acme/site"}),
        )
    };
    let slot = core_vault::Slot {
        scope: if platform {
            core_protection::vault::VaultScope::Platform
        } else {
            core_protection::vault::VaultScope::Tenant(f.tenant)
        },
        credential,
        credential_type: kind,
        binding: types.get(kind).unwrap().binding_digest(&properties).unwrap(),
    };
    core_vault::open(keys, &slot, envelope).unwrap().expose().clone()
}

fn vault_lines(lines: &[Value]) -> Vec<&Value> {
    lines.iter().filter(|line| line["scope"] == json!("vault")).collect()
}

/// C6: `status` counts the vault rows of each tenant and of the platform per key id, and exits
/// `1` while one is off the current key.
#[sqlx::test(migrations = false)]
async fn status_counts_vault_rows_per_kid(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let (old, new) = (ring(1, &[]), ring(2, &[1]));
    vault_row(&f, &old, false, "one", "vaultStatusSecret1").await;
    vault_row(&f, &new, false, "two", "vaultStatusSecret2").await;
    vault_row(&f, &old, true, "relay", "vaultStatusSecret3").await;

    let mut out = Vec::new();
    let outcome = status(&f.db, &f.base, &new, None, true, &mut out).await.unwrap();
    let text = String::from_utf8(out).unwrap();
    assert_eq!(outcome, Outcome::Remaining, "{text}");
    assert!(!text.contains("vaultStatusSecret"), "{text}");
    let lines: Vec<Value> = text.lines().map(|line| serde_json::from_str(line).unwrap()).collect();
    let vault = vault_lines(&lines);
    assert_eq!(vault.len(), 3, "{lines:?}");
    let tenant = Some(json!(f.tenant));
    for (owner, key) in [(tenant.clone(), kid(1)), (tenant, kid(2)), (Some(Value::Null), kid(1))] {
        let line = vault
            .iter()
            .find(|line| Some(line["tenantId"].clone()) == owner && line["keyId"] == json!(key))
            .unwrap();
        assert_eq!(line["rows"], json!(1), "{line}");
        assert_eq!(line["known"], json!(true), "{line}");
    }
    // `--tenant` leaves the platform's rows out.
    let mut out = Vec::new();
    status(&f.db, &f.base, &new, Some(SLUG), false, &mut out).await.unwrap();
    let text = String::from_utf8(out).unwrap();
    assert!(
        text.contains(&format!("vault tenant {} key {} known true rows 1", f.tenant, kid(1))),
        "{text}"
    );
    assert!(!text.contains("vault platform"), "{text}");
}

/// C6: `rewrap` seals every vault row off the current key under it, and `secretUpdatedAt` (the
/// row's `updated_at`) stays.
#[sqlx::test(migrations = false)]
async fn rewrap_reseals_vault_rows_without_touching_secret_updated_at(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let (old, new) = (ring(1, &[]), ring(2, &[1]));
    let credential = vault_row(&f, &old, false, "deploy", "rewrapSecret1").await;
    let (before, updated) = vault_stored(&f, false, credential).await.unwrap();
    let emitted = f.emitted().await;

    let (outcome, out) = f.rewrap(&new, 500).await;

    assert_eq!(outcome, Outcome::Done, "{out}");
    assert!(out.contains("rows off the current key: 0"), "{out}");
    assert!(!out.contains("rewrapSecret1"), "{out}");
    let (after, updated_after) = vault_stored(&f, false, credential).await.unwrap();
    assert_ne!(after, before);
    assert_eq!(core_vault::claimed_kid(&after), Some(new.current()));
    assert_eq!(
        vault_opened(&ring(2, &[]), &f, false, credential, &after),
        json!({"token": "rewrapSecret1"})
    );
    assert_eq!(updated_after, updated);
    assert!(updated.is_string(), "{updated}");
    assert_eq!(f.emitted().await, emitted);
    let (outcome, _) = f.rewrap(&new, 500).await;
    assert_eq!(outcome, Outcome::Done);
    assert_eq!(vault_stored(&f, false, credential).await.unwrap().0, after);
}

/// C6: `rewrap` reaches the platform's rows and a decommissioned tenant's, across batches.
#[sqlx::test(migrations = false)]
async fn rewrap_reaches_platform_and_decommissioned_rows(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let (old, new) = (ring(1, &[]), ring(2, &[1]));
    let mut tenant_rows = Vec::new();
    for n in 0..3 {
        tenant_rows.push(vault_row(&f, &old, false, &format!("deploy-{n}"), "decommissionedSecret").await);
    }
    let platform = vault_row(&f, &old, true, "relay", "platformSecret").await;
    f.decommission().await;

    let (outcome, out) = f.rewrap(&new, 2).await;

    assert_eq!(outcome, Outcome::Done, "{out}");
    for credential in tenant_rows {
        let (envelope, _) = vault_stored(&f, false, credential).await.unwrap();
        assert_eq!(core_vault::claimed_kid(&envelope), Some(new.current()));
    }
    let (envelope, _) = vault_stored(&f, true, platform).await.unwrap();
    assert_eq!(core_vault::claimed_kid(&envelope), Some(new.current()));
    assert_eq!(
        vault_opened(&new, &f, true, platform, &envelope),
        json!({"password": "platformSecret"})
    );
}

/// C6: `clear --credential` removes a vault secret only when it does not open, and audits
/// `*.secret-cleared` with reason `unopenable`.
#[sqlx::test(migrations = false)]
async fn clear_removes_only_an_unopenable_vault_secret(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let keys = ring(2, &[1]);
    let opens = vault_row(&f, &ring(1, &[]), false, "opens", "clearOpens").await;
    let lost = vault_row(&f, &ring(3, &[]), false, "lost", "clearLost").await;
    let spoiled = vault_row(&f, &keys, true, "relay", "clearSpoiled").await;
    f.tdb
        .run_as_platform(&format!(
            "UPDATE platform_credential_secret SET envelope = overlay(envelope placing \
             decode(lpad(to_hex(get_byte(envelope, octet_length(envelope) - 1) # 1), 2, '0'), 'hex') \
             from octet_length(envelope) for 1) WHERE credential_id = '{spoiled}'"
        ))
        .await;
    let queue = crate::testing::audit_queue_on(&f.db).await;
    let target =
        |tenant: Option<&'static str>, credential: Uuid, unmatched_kid: Option<&'static str>| vault::VaultTarget {
            tenant,
            credential,
            unmatched_kid,
        };
    let run = |target: vault::VaultTarget<'static>| {
        let (db, keys, queue) = (f.db.clone(), &keys, &queue);
        async move {
            let mut out = Vec::new();
            let outcome = vault::clear(&db, keys, queue, target, &mut out).await.unwrap();
            (outcome, String::from_utf8(out).unwrap())
        }
    };
    // A secret that opens is kept.
    let (outcome, out) = run(target(Some(SLUG), opens, None)).await;
    assert_eq!(outcome, Outcome::Remaining, "{out}");
    assert!(vault_stored(&f, false, opens).await.is_some());
    // A key outside the ring needs its exact key id.
    let (outcome, _) = run(target(Some(SLUG), lost, None)).await;
    assert_eq!(outcome, Outcome::Remaining);
    let three: &'static str = Box::leak(kid(3).into_boxed_str());
    let (outcome, out) = run(target(Some(SLUG), lost, Some(three))).await;
    assert_eq!(outcome, Outcome::Done, "{out}");
    assert!(vault_stored(&f, false, lost).await.is_none());
    // A tag that does not verify goes without one.
    let (outcome, out) = run(target(None, spoiled, None)).await;
    assert_eq!(outcome, Outcome::Done, "{out}");
    assert!(vault_stored(&f, true, spoiled).await.is_none());
    assert!(!out.contains("clearSpoiled"), "{out}");
    // Each removal is one audit entry in the queue, without a value.
    let mut admin = f.tdb.admin().await;
    let queued: Vec<String> = sqlx::query_scalar(
        "SELECT convert_from(payload, 'UTF8') FROM audit_queue.outbox \
         UNION ALL SELECT convert_from(payload, 'UTF8') FROM audit_queue.platform_outbox",
    )
    .fetch_all(&mut admin)
    .await
    .unwrap();
    let cleared: Vec<&String> = queued.iter().filter(|p| p.contains("secret-cleared")).collect();
    assert_eq!(cleared.len(), 2, "{queued:?}");
    assert!(cleared.iter().all(|p| p.contains("unopenable")), "{cleared:?}");
    assert!(
        queued
            .iter()
            .all(|p| !p.contains("clearLost") && !p.contains("clearSpoiled"))
    );
}

/// Kn-dev spec p4/02 C2: fills `purpose`'s ring (a fresh `current` and `next`) sealed under `keys`.
async fn module_ring(f: &Fixture, keys: &FieldKeys, purpose: core_modules::ring::Purpose) {
    let mut tx = f.db.begin_platform("test: module signing keys").await.unwrap();
    let added = core_modules::keys::fill(&mut tx, keys, purpose).await.unwrap();
    tx.commit().await.unwrap();
    assert_eq!(added.len(), 2);
}

/// Every stored module signing key, as the protection commands read them.
async fn module_keys(f: &Fixture) -> Vec<core_modules::keys::KeyRow> {
    let mut tx = f.db.begin_platform("test: module signing keys").await.unwrap();
    let rows = core_modules::keys::all(&mut tx).await.unwrap();
    tx.commit().await.unwrap();
    rows
}

fn module_key(
    rows: &[core_modules::keys::KeyRow],
    purpose: core_modules::ring::Purpose,
    state: core_modules::ring::State,
) -> core_modules::keys::KeyRow {
    rows.iter()
        .find(|row| row.purpose == purpose && row.state == state)
        .cloned()
        .unwrap()
}

/// Kn-dev spec p4/02 C2: `status` counts the module signing keys per key id with `purpose:
/// module-signing`, only without `--tenant`.
#[sqlx::test(migrations = false)]
async fn status_counts_module_signing_keys(pool: PgPoolOptions, connect: PgConnectOptions) {
    use core_modules::ring::Purpose;
    let f = Fixture::new(pool, connect).await;
    let (old, new) = (ring(1, &[]), ring(2, &[1]));
    module_ring(&f, &old, Purpose::ModuleCall).await;
    module_ring(&f, &new, Purpose::PrincipalGrant).await;

    let (outcome, lines) = f.status(&new).await;
    assert_eq!(outcome, Outcome::Remaining, "{lines:?}");
    let signing: Vec<&Value> = lines
        .iter()
        .filter(|line| line["purpose"] == json!("module-signing"))
        .collect();
    assert_eq!(signing.len(), 2, "{lines:?}");
    for key in [kid(1), kid(2)] {
        let line = signing.iter().find(|line| line["keyId"] == json!(key)).unwrap();
        assert_eq!(
            **line,
            json!({"scope": "vault", "tenantId": null, "purpose": "module-signing", "keyId": key, "known": true, "rows": 2})
        );
    }
    // A credential line has no `purpose`.
    vault_row(&f, &new, true, "relay", "moduleStatusSecret").await;
    let (_, lines) = f.status(&new).await;
    let credential = vault_lines(&lines)
        .into_iter()
        .find(|line| line.get("purpose").is_none())
        .unwrap();
    assert_eq!(credential["tenantId"], Value::Null, "{credential}");
    // The text form names the purpose; `--tenant` leaves the keys out.
    let mut out = Vec::new();
    status(&f.db, &f.base, &new, None, false, &mut out).await.unwrap();
    let text = String::from_utf8(out).unwrap();
    assert!(
        text.contains(&format!(
            "vault platform purpose module-signing key {} known true rows 2",
            kid(1)
        )),
        "{text}"
    );
    let mut out = Vec::new();
    status(&f.db, &f.base, &new, Some(SLUG), false, &mut out).await.unwrap();
    let text = String::from_utf8(out).unwrap();
    assert!(!text.contains("module-signing"), "{text}");
}

/// Kn-dev spec p4/02 C2: `rewrap` seals every module signing key off the current field key again
/// under it, keeps both halves of each key, emits nothing, and reports a key it cannot open.
#[sqlx::test(migrations = false)]
async fn rewrap_reseals_module_signing_keys(pool: PgPoolOptions, connect: PgConnectOptions) {
    use core_modules::ring::Purpose;
    let f = Fixture::new(pool, connect).await;
    let (old, new) = (ring(1, &[]), ring(2, &[1]));
    module_ring(&f, &old, Purpose::PrincipalGrant).await;
    // Sealed under a field key outside the ring.
    module_ring(&f, &ring(3, &[]), Purpose::ModuleCall).await;
    let before = module_keys(&f).await;
    let platform_events = || async {
        let mut admin = f.tdb.admin().await;
        let count: i64 = sqlx::query_scalar("SELECT count(*) FROM platform_outbox")
            .fetch_one(&mut admin)
            .await
            .unwrap();
        count
    };
    let emitted = (f.emitted().await, platform_events().await);

    let (outcome, out) = f.rewrap(&new, 500).await;

    assert_eq!(outcome, Outcome::Remaining, "{out}");
    let after = module_keys(&f).await;
    for row in &after {
        let was = before.iter().find(|was| was.id == row.id).unwrap();
        assert_eq!((&row.kid, &row.public_jwk), (&was.kid, &was.public_jwk));
        match row.purpose {
            Purpose::PrincipalGrant => {
                assert_eq!(core_vault::claimed_kid(&row.envelope), Some(new.current()));
                let opened = core_modules::ring::open(&new, row.stored()).unwrap();
                assert_eq!(opened.kid(), row.kid);
            }
            Purpose::ModuleCall => {
                assert_eq!(row.envelope, was.envelope);
                assert!(
                    out.contains(&format!(
                        "unreadable: module-signing module-call key {} kid {} reason unknown-key",
                        row.id, row.kid
                    )),
                    "{out}"
                );
            }
        }
    }
    assert_eq!(
        (f.emitted().await, platform_events().await),
        emitted,
        "a rewrap changes no key a replica holds"
    );
    assert!(!out.contains("pkcs8"), "{out}");
}

/// Kn-dev spec p4/02 C2: `clear --module-signing-key` removes a key only when it does not open
/// (an exact key id for a field key outside the ring), fills the ring in the same transaction
/// and broadcasts it; a key whose public half differs from its private key goes too.
#[sqlx::test(migrations = false)]
async fn clear_deletes_an_unopenable_key_and_refills_the_ring(pool: PgPoolOptions, connect: PgConnectOptions) {
    use core_modules::ring::{Purpose, State};
    let f = Fixture::new(pool, connect).await;
    let keys = ring(2, &[1]);
    module_ring(&f, &ring(3, &[]), Purpose::ModuleCall).await;
    module_ring(&f, &keys, Purpose::PrincipalGrant).await;
    let rows = module_keys(&f).await;
    let lost = module_key(&rows, Purpose::ModuleCall, State::Current);
    let lost_next = module_key(&rows, Purpose::ModuleCall, State::Next);
    let opens = module_key(&rows, Purpose::PrincipalGrant, State::Current);
    let spoiled = module_key(&rows, Purpose::PrincipalGrant, State::Next);
    let emitter = crate::testing::emitter_on(&f.db).await;
    let run = |id: Uuid, unmatched: Option<String>| {
        let (db, keys, emitter) = (f.db.clone(), &keys, &emitter);
        async move {
            let mut out = Vec::new();
            let outcome = module_keys::clear(&db, keys, emitter, id, unmatched.as_deref(), &mut out)
                .await
                .unwrap();
            (outcome, String::from_utf8(out).unwrap())
        }
    };
    let platform_outbox = || async {
        let mut admin = f.tdb.admin().await;
        let rows: Vec<String> =
            sqlx::query_scalar("SELECT convert_from(payload, 'UTF8') FROM platform_outbox ORDER BY seq")
                .fetch_all(&mut admin)
                .await
                .unwrap();
        rows
    };
    let before = platform_outbox().await.len();

    // A key that opens stays; so does one outside the ring without its exact key id.
    assert_eq!(run(opens.id, None).await.0, Outcome::Remaining);
    assert_eq!(run(lost.id, None).await.0, Outcome::Remaining);
    assert_eq!(run(lost.id, Some(kid(1))).await.0, Outcome::Remaining);
    assert_eq!(run(Uuid::now_v7(), None).await.0, Outcome::Remaining);
    assert_eq!(module_keys(&f).await.len(), 4);
    assert_eq!(platform_outbox().await.len(), before);

    // With it, the key goes and the ring gets a fresh `current`.
    let (outcome, out) = run(lost.id, Some(kid(3))).await;
    assert_eq!(outcome, Outcome::Done, "{out}");
    let rows = module_keys(&f).await;
    let current = module_key(&rows, Purpose::ModuleCall, State::Current);
    assert_ne!(current.id, lost.id);
    assert!(core_modules::ring::open(&keys, current.stored()).is_ok());
    assert_eq!(module_key(&rows, Purpose::ModuleCall, State::Next).id, lost_next.id);
    assert!(
        out.contains(&format!("cleared: module-signing module-call key {}", lost.id)),
        "{out}"
    );
    assert!(
        out.contains(&format!("filled: module-signing module-call kid {}", current.kid)),
        "{out}"
    );

    // A public half that differs from its private key is unopenable too.
    f.tdb
        .run_as_platform(&format!(
            "UPDATE module_signing_key SET public_jwk = \
             (SELECT public_jwk FROM module_signing_key WHERE id = '{}') WHERE id = '{}'",
            opens.id, spoiled.id
        ))
        .await;
    let (outcome, out) = run(spoiled.id, None).await;
    assert_eq!(outcome, Outcome::Done, "{out}");
    let rows = module_keys(&f).await;
    let next = module_key(&rows, Purpose::PrincipalGrant, State::Next);
    assert_ne!(next.id, spoiled.id);
    assert_eq!(module_key(&rows, Purpose::PrincipalGrant, State::Current).id, opens.id);

    // Each clear broadcasts `module-signing-keys` and audits `platform-credential.secret-cleared`.
    let emitted = platform_outbox().await;
    let changed = emitted[before..]
        .iter()
        .filter(|payload| payload.contains("module-signing-keys"))
        .count();
    assert_eq!(changed, 2, "{emitted:?}");
    let mut admin = f.tdb.admin().await;
    let audited: Vec<String> =
        sqlx::query_scalar("SELECT convert_from(payload, 'UTF8') FROM audit_queue.platform_outbox ORDER BY seq")
            .fetch_all(&mut admin)
            .await
            .unwrap();
    let cleared: Vec<&String> = audited
        .iter()
        .filter(|payload| payload.contains("platform-credential.secret-cleared"))
        .collect();
    assert_eq!(cleared.len(), 2, "{audited:?}");
    for (payload, key) in cleared.iter().zip([&lost, &spoiled]) {
        assert!(payload.contains("module-signing-key"), "{payload}");
        assert!(payload.contains(&key.id.to_string()), "{payload}");
        assert!(payload.contains("unopenable"), "{payload}");
        assert!(!payload.contains("pkcs8"), "{payload}");
    }
}

/// Kn-dev spec p9/10 R15: an ACME account key and a certificate key, each sealed under `keys`.
async fn custom_host_keys(f: &Fixture, keys: &FieldKeys, host: &str) -> (Uuid, Uuid) {
    use crate::certificates::store;
    // The host's holding, which a certificate key belongs to.
    let mut admin = f.tdb.admin().await;
    sqlx::query(
        "INSERT INTO custom_host (host, tenant_id, domain_id, org_node_id, generation, record_name, record_value) \
         VALUES ($1, $2, $3, $2, 1, '_kn-challenge.' || $1, 'proof')",
    )
    .bind(host)
    .bind(f.tenant)
    .bind(Uuid::now_v7())
    .execute(&mut admin)
    .await
    .unwrap();
    drop(admin);
    let mut tx = f.db.begin_platform("test: custom-host keys").await.unwrap();
    let account = store::account_or_create(&mut tx, keys, &format!("https://{host}/directory"))
        .await
        .unwrap()
        .unwrap();
    let (_, pkcs8) = kn_jose::SigningKey::generate().unwrap();
    let key = store::insert_key(&mut tx, keys, host, 1, &pkcs8)
        .await
        .unwrap()
        .unwrap();
    tx.commit().await.unwrap();
    (account.id, key)
}

/// The envelopes of an account key and a certificate key, as stored.
async fn custom_host_envelopes(f: &Fixture, account: Uuid, key: Uuid) -> (Vec<u8>, Vec<u8>) {
    let mut admin = f.tdb.admin().await;
    let account: Vec<u8> = sqlx::query_scalar("SELECT envelope FROM acme_account WHERE id = $1")
        .bind(account)
        .fetch_one(&mut admin)
        .await
        .unwrap();
    let key: Vec<u8> = sqlx::query_scalar("SELECT envelope FROM custom_host_key WHERE id = $1")
        .bind(key)
        .fetch_one(&mut admin)
        .await
        .unwrap();
    (account, key)
}

/// Kn-dev spec p9/10 R15: `status` counts the ACME account keys and the certificate keys per key
/// id, and `rewrap` seals each again under the current field key under its own slot, keeps the
/// key, and reports a key it cannot open.
#[sqlx::test(migrations = false)]
async fn custom_host_keys_are_counted_and_rewrapped(pool: PgPoolOptions, connect: PgConnectOptions) {
    use crate::certificates::store;
    let f = Fixture::new(pool, connect).await;
    let (old, new) = (ring(1, &[]), ring(2, &[1]));
    let (account, key) = custom_host_keys(&f, &old, "acme.example.com").await;
    // Sealed under a field key outside the ring.
    let (lost_account, lost_key) = custom_host_keys(&f, &ring(3, &[]), "lost.example.com").await;

    let (outcome, lines) = f.status(&new).await;
    assert_eq!(outcome, Outcome::Remaining, "{lines:?}");
    for purpose in [store::ACCOUNT_PURPOSE, store::TLS_PURPOSE] {
        let line = lines
            .iter()
            .find(|line| line["purpose"] == json!(purpose) && line["keyId"] == json!(kid(1)))
            .unwrap_or_else(|| panic!("no {purpose} line: {lines:?}"));
        assert_eq!(
            *line,
            json!({"scope": "vault", "tenantId": null, "purpose": purpose, "keyId": kid(1), "known": true, "rows": 1})
        );
    }

    let before = custom_host_envelopes(&f, lost_account, lost_key).await;
    let (outcome, out) = f.rewrap(&new, 500).await;
    assert_eq!(outcome, Outcome::Remaining, "{out}");
    let (account_envelope, key_envelope) = custom_host_envelopes(&f, account, key).await;
    assert_eq!(claimed_kid(&account_envelope), Some(new.current()));
    assert_eq!(claimed_kid(&key_envelope), Some(new.current()));
    let mut tx = f.db.begin_platform("test: custom-host keys").await.unwrap();
    let opened = store::account_or_create(&mut tx, &new, "https://acme.example.com/directory")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(opened.id, account, "the same account opens under the new key");
    assert!(store::open_key(&mut tx, &new, key).await.unwrap().unwrap().is_ok());
    tx.commit().await.unwrap();
    assert_eq!(custom_host_envelopes(&f, lost_account, lost_key).await, before);
    for (purpose, id) in [(store::ACCOUNT_PURPOSE, lost_account), (store::TLS_PURPOSE, lost_key)] {
        assert!(
            out.contains(&format!("unreadable: {purpose} key {id} reason unknown-key")),
            "{out}"
        );
    }
    assert!(!out.contains("pkcs8"), "{out}");
    // `--tenant` leaves the platform's keys out.
    let mut out = Vec::new();
    status(&f.db, &f.base, &new, Some(SLUG), false, &mut out).await.unwrap();
    let text = String::from_utf8(out).unwrap();
    assert!(
        !text.contains("acme-account") && !text.contains("custom-host-tls"),
        "{text}"
    );
}
