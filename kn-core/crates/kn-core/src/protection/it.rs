//! Spec p2/21 Annex C: the operator commands against a database. Rows are written with the
//! ring's own `seal`, so a test can place a value under any key, or an altered one.
#![allow(dead_code)] // shared fixtures: not every test of the module uses each helper
#![allow(clippy::unwrap_used)]

use std::sync::Arc;
use std::time::Duration;

use axum::http::{Method, StatusCode};
use core_metadata::define;
use core_metadata::loader::Loader;
use core_metadata::store::Tx;
use core_metadata::{Actor, Pipeline, Request};
use core_outbox::Emitter;
use core_protection::{DekId, DekState, FieldKeys, KeyError, Owner, PURPOSE_FIELD, claimed_dek};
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

/// A pod's keys over the database: the ring `[n; 32]` and the database directory (spec p10/18 R4).
fn pod(db: &Db, n: u8) -> (FieldKeys, Arc<keys::DbDirectory>) {
    let keys = FieldKeys::new([n; 32], Vec::new()).unwrap();
    let directory = keys::attach(&keys, db.clone(), None, keys::ProviderConfig::from(|_| None).unwrap()).unwrap();
    (keys, directory)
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
        let tenant = crate::testing::parse_any(done.tenant["id"].as_str().unwrap()).unwrap();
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
        let attributes =
            json!({"name": name, "idPrefix": crate::testing::test_prefix(name), "displayName": name, "fields": fields});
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

    async fn seal(&self, keys: &FieldKeys, column: &Column, record: Uuid, value: &Value) -> Vec<u8> {
        keys.ensure_seal(Owner::Tenant(self.tenant), PURPOSE_FIELD)
            .await
            .unwrap();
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
        let sealed = self.seal(keys, column, record, &json!(value)).await;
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

    async fn opened(&self, keys: &FieldKeys, column: &Column, record: Uuid, envelope: &[u8]) -> Value {
        keys.ensure_envelope(Owner::Tenant(self.tenant), envelope)
            .await
            .unwrap();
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
        let outcome = rewrap(&self.db, &self.base, keys, None, batch, &mut out).await.unwrap();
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

fn owner(f: &Fixture) -> Owner {
    Owner::Tenant(f.tenant)
}

/// Spec p10/18 R3, R5: the first seal creates the one ACTIVE DEK; another pod reads the same row,
/// and two creators racing leave exactly one.
#[sqlx::test(migrations = false)]
async fn the_first_seal_creates_one_active_dek_and_pods_share_it(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let (a, dir_a) = pod(&f.db, 1);
    let (b, _) = pod(&f.db, 1);
    let (first, second) = tokio::join!(
        a.ensure_seal(owner(&f), PURPOSE_FIELD),
        b.ensure_seal(owner(&f), PURPOSE_FIELD)
    );
    first.unwrap();
    second.unwrap();
    let rows = dir_a.rows(owner(&f)).await.unwrap();
    let active: Vec<_> = rows.iter().filter(|r| r.state == DekState::Active).collect();
    assert_eq!(active.len(), 1, "one ACTIVE per tenant and purpose");
    assert_eq!(a.current_dek(owner(&f), PURPOSE_FIELD).await.unwrap(), active[0].id);
    assert_eq!(b.current_dek(owner(&f), PURPOSE_FIELD).await.unwrap(), active[0].id);
    // The key is wrapped, never the plaintext: the row holds no 32-byte key.
    assert_ne!(active[0].wrapped.len(), 32);
}

/// R22, R24: a rotation makes a new ACTIVE DEK; `rewrap` seals every row under it without
/// touching `updatedAt`, versions or events; a rerun has nothing to do.
#[sqlx::test(migrations = false)]
async fn rotation_then_rewrap_moves_rows_to_the_new_dek(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let (keys, dir) = pod(&f.db, 1);
    let column = f.column("note").await;
    f.put(&keys, &column, id(1), "kept").await;
    let before = f.stored(&column, id(1)).await.unwrap();
    let old = claimed_dek(&before).unwrap();
    let updated = f.updated_at(&column, id(1)).await;
    let emitted = f.emitted().await;
    let version = f.current_version(&column).await;

    let new = dir.rotate(owner(&f), PURPOSE_FIELD).await.unwrap();
    keys.evict(old);
    keys.cache().clear();
    assert_ne!(new, old);
    let (outcome, _) = f.status(&keys).await;
    assert_eq!(outcome, Outcome::Remaining, "a row is off the active DEK");

    let (outcome, out) = f.rewrap(&keys, 500).await;
    assert_eq!(outcome, Outcome::Done, "{out}");
    let after = f.stored(&column, id(1)).await.unwrap();
    assert_eq!(claimed_dek(&after), Some(new));
    assert_eq!(f.opened(&keys, &column, id(1), &after).await, json!("kept"));
    assert_eq!(f.updated_at(&column, id(1)).await, updated);
    assert_eq!(f.emitted().await, emitted);
    assert_eq!(f.current_version(&column).await, version);
    let (outcome, _) = f.status(&keys).await;
    assert_eq!(outcome, Outcome::Done);
    let (outcome, _) = f.rewrap(&keys, 500).await;
    assert_eq!(outcome, Outcome::Done);
    assert_eq!(
        f.stored(&column, id(1)).await.unwrap(),
        after,
        "a rerun has nothing to do"
    );
}

/// R27, R29: revoke makes writes and reads fail with the revoked reasons once the cache is
/// evicted; restore brings the same keys back and the data reads again.
#[sqlx::test(migrations = false)]
async fn revoke_and_restore(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let (keys, dir) = pod(&f.db, 1);
    let column = f.column("note").await;
    f.put(&keys, &column, id(1), "secret").await;
    let stored = f.stored(&column, id(1)).await.unwrap();
    let dek = claimed_dek(&stored).unwrap();

    assert_eq!(dir.revoke(owner(&f)).await.unwrap(), vec![dek]);
    keys.evict(dek);
    keys.cache().clear();
    assert_eq!(keys.ensure_seal(owner(&f), PURPOSE_FIELD).await, Err(KeyError::Revoked));
    assert_eq!(
        keys.ensure_envelope(owner(&f), &stored).await,
        Err(core_protection::OpenFailure::KeyRevoked)
    );

    dir.check_provider(owner(&f)).await.unwrap();
    assert_eq!(dir.restore(owner(&f)).await.unwrap(), vec![dek]);
    keys.cache().clear();
    assert_eq!(f.opened(&keys, &column, id(1), &stored).await, json!("secret"));
    keys.ensure_seal(owner(&f), PURPOSE_FIELD).await.unwrap();
}

/// R30, R26: destroy needs the exact ids, the minimum days since revocation and no value still
/// sealed under the key; it empties the wrapped bytes, and nothing opens again.
#[sqlx::test(migrations = false)]
async fn destroy_is_confirmed_aged_and_final(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let (keys, dir) = pod(&f.db, 1);
    let column = f.column("note").await;
    f.put(&keys, &column, id(1), "gone").await;
    let stored = f.stored(&column, id(1)).await.unwrap();
    let dek = claimed_dek(&stored).unwrap();
    dir.revoke(owner(&f)).await.unwrap();

    assert_eq!(
        dir.destroy(owner(&f), &[DekId::new()], &[]).await,
        Err(keys::ActionError::ConfirmationMismatch)
    );
    assert_eq!(
        dir.destroy(owner(&f), &[dek], &[]).await,
        Err(keys::ActionError::TooSoon(7))
    );
    let mut admin = f.tdb.admin().await;
    sqlx::query("UPDATE data_key SET revoked_at = now() - interval '8 days'")
        .execute(&mut admin)
        .await
        .unwrap();
    assert_eq!(
        dir.destroy(owner(&f), &[dek], &[dek]).await,
        Err(keys::ActionError::InUse)
    );
    assert_eq!(dir.destroy(owner(&f), &[dek], &[]).await.unwrap(), vec![dek]);

    keys.cache().clear();
    let rows = dir.rows(owner(&f)).await.unwrap();
    assert!(
        rows.iter()
            .all(|r| r.state == DekState::Destroyed && r.wrapped.is_empty())
    );
    assert_eq!(
        keys.ensure_envelope(owner(&f), &stored).await,
        Err(core_protection::OpenFailure::KeyDestroyed)
    );
    assert_eq!(
        keys.ensure_seal(owner(&f), PURPOSE_FIELD).await,
        Err(KeyError::Destroyed)
    );
}

/// R25: a KEK re-wrap changes the key rows only, never a value; the DEK keeps opening it.
#[sqlx::test(migrations = false)]
async fn rewrap_keys_changes_only_the_key_rows(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let (keys, dir) = pod(&f.db, 1);
    let column = f.column("note").await;
    f.put(&keys, &column, id(1), "kept").await;
    let stored = f.stored(&column, id(1)).await.unwrap();
    let before = dir.rows(owner(&f)).await.unwrap();

    // Nothing is off the configured KEK: no change.
    assert_eq!(dir.rewrap_keys(owner(&f)).await.unwrap(), 0);
    assert_eq!(dir.rows(owner(&f)).await.unwrap(), before);

    // A new master joins the ring and becomes current: the local provider's wrap is moved.
    let ring = FieldKeys::new([2; 32], vec![[1; 32]]).unwrap();
    let moved = keys::attach(&ring, f.db.clone(), None, keys::ProviderConfig::from(|_| None).unwrap()).unwrap();
    assert_eq!(moved.rewrap_keys(owner(&f)).await.unwrap(), 1);
    assert_eq!(
        moved.rewrap_keys(owner(&f)).await.unwrap(),
        0,
        "a rerun has nothing to do"
    );
    assert_eq!(f.stored(&column, id(1)).await.unwrap(), stored, "values are untouched");
    assert_eq!(f.opened(&ring, &column, id(1), &stored).await, json!("kept"));
}

/// Kn-dev spec p6/17 R31: a rotation of the `documents` key leaves every sealed form column off it;
/// `status` counts them, `rewrap` moves them and the form still opens, and a key with a sealed
/// form under it counts as in use.
#[sqlx::test(migrations = false)]
async fn documents_key_covers_every_form_column(pool: PgPoolOptions, connect: PgConnectOptions) {
    use crate::authz_it::form_documents;
    let f = form_documents::Fixture::new(pool, connect, &[]).await;
    f.template(form_documents::template(json!({}))).await;
    f.signed().await;
    let draft = f.started().await;
    f.reviewed(&draft).await;
    let db = f.h.tdb.db();
    let tenant = f.h.b.uuid();
    let owner = Owner::Tenant(tenant);
    let (keys, dir) = pod(&db, 7);
    let slug = Some(f.h.b.slug);

    let lines = documents::status_lines(&db, &keys, slug).await.unwrap();
    assert_eq!(lines.len(), 1, "one documents key: {lines:?}");
    assert!(lines[0].known);
    // Two forms' answers, the open review's content and PDF (a signature deletes its own), one
    // evidence and one document.
    let rows = lines[0].rows;
    assert_eq!(rows, 6, "{lines:?}");
    let old = vault::parse_dek(&lines[0].key_id).unwrap();
    let in_use = keys_in_use(&db, f.catalog(), &keys, tenant, &[old]).await.unwrap();
    assert_eq!(in_use, [old]);

    let new = dir.rotate(owner, core_protection::PURPOSE_DOCUMENTS).await.unwrap();
    keys.cache().clear();
    let found = one_tenant_row(&db, tenant).await;
    let mut out = Vec::new();
    let left = documents::rewrap(&db, &keys, &found, 2, &mut out).await.unwrap();
    assert_eq!(left, 0, "{}", String::from_utf8_lossy(&out));
    let lines = documents::status_lines(&db, &keys, slug).await.unwrap();
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(vault::parse_dek(&lines[0].key_id), Some(new));
    assert_eq!(lines[0].rows, rows);
    assert!(
        keys_in_use(&db, f.catalog(), &keys, tenant, &[old])
            .await
            .unwrap()
            .is_empty()
    );

    f.forget_keys();
    let path = format!("form-documents/{draft}");
    let (status, body) = f.call(f.signer, Method::GET, &path, None).await;
    assert_eq!(status, StatusCode::OK, "the moved form still opens: {body}");
    dir.revoke_purpose(owner, Some(core_protection::PURPOSE_DOCUMENTS))
        .await
        .unwrap();
    f.forget_keys();
    let (status, body) = f.call(f.signer, Method::GET, &path, None).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert_eq!(body["errors"][0]["code"], "DOCUMENT_KEY_UNAVAILABLE", "{body}");
}

async fn one_tenant_row(db: &Db, tenant: Uuid) -> core_tenancy::registry::Tenant {
    tenant_by_id(db, tenant).await.unwrap().unwrap()
}
