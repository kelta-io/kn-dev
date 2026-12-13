//! Tenant isolation of every store statement and history read (spec p1/02 R7; kn-core
//! `CLAUDE.md` → Database): each check runs in a normal tenant transaction and again under
//! `kn_db::testing::predicate_only_tx`, where RLS is off and only the explicit predicate isolates.

#![allow(clippy::unwrap_used)]

use kn_db::testing::predicate_only_tx;
use serde_json::json;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use uuid::Uuid;

use super::*;
use crate::actor::Actor;
use crate::history::{self, RecordAccess};
use crate::pipeline::Request;
use crate::testing::{Fixture, begin, install, scope, tenant};

const ALL: history::Window = history::Window { size: 1000, skip: 0 };

struct Anyone;

impl RecordAccess for Anyone {
    fn can_read(&self, _: &Collection, _: Uuid) -> bool {
        true
    }
}

fn id(record: &Record) -> Uuid {
    Uuid::parse_str(record["id"].as_str().unwrap()).unwrap()
}

/// Every read and write of the tenant's transaction sees its own rows only: `other` is a record
/// of another tenant with the same natural key as `own`.
async fn sees_only_own_rows(f: &Fixture, tx: &mut TenantTx<'_>, own: Uuid, other: Uuid, rls: &str) {
    let tools = f.collection("tools");
    let tenants = f.collection("tenants");
    let mut t = Tx::Tenant(tx);
    let listed: Vec<Uuid> = list(&mut t, tools).await.unwrap().iter().map(id).collect();
    assert_eq!(listed, [own], "{rls}: list");
    let tenant_rows: Vec<Uuid> = list(&mut t, tenants).await.unwrap().iter().map(id).collect();
    assert_eq!(
        tenant_rows,
        [f.tenant.as_uuid()],
        "{rls}: list of the self-scoped tenants"
    );
    assert!(
        find(&mut t, tools, other, false).await.unwrap().is_none(),
        "{rls}: find"
    );
    assert!(
        find(&mut t, tools, other, true).await.unwrap().is_none(),
        "{rls}: find for update"
    );
    let named: Vec<Uuid> = find_by(&mut t, tools, "name", &json!("same"))
        .await
        .unwrap()
        .iter()
        .map(id)
        .collect();
    assert_eq!(named, [own], "{rls}: find_by");
    assert!(!exists(&mut t, tools, other).await.unwrap(), "{rls}: exists");
    let name = tools.field("name").unwrap();
    assert!(
        !unique_taken(&mut t, tools, name, &json!("same"), Some(own), None)
            .await
            .unwrap(),
        "{rls}: unique_taken"
    );
    let mut changes = Record::new();
    changes.insert("size".into(), json!(9));
    assert!(
        update(&mut t, tools, other, &changes).await.unwrap().is_none(),
        "{rls}: update"
    );
    assert!(delete(&mut t, tools, other).await.unwrap().is_none(), "{rls}: delete");
    assert_eq!(
        history::list(&mut t, tools, other, ALL, &Anyone)
            .await
            .unwrap_err()
            .status(),
        404,
        "{rls}: history"
    );
    let (own_history, _) = history::list(&mut t, tools, own, ALL, &Anyone).await.unwrap();
    assert_eq!(own_history.len(), 1, "{rls}: own history");
    let mut record = Record::new();
    let new_id = Uuid::now_v7();
    record.insert("id".into(), json!(new_id.to_string()));
    record.insert("name".into(), json!("fresh"));
    record.insert("updatedAt".into(), json!("2026-11-01T00:00:00Z"));
    insert(&mut t, tools, &record).await.unwrap();
    assert!(
        exists(&mut t, tools, new_id).await.unwrap(),
        "{rls}: insert binds the tenant"
    );
}

#[sqlx::test(migrations = false)]
async fn every_statement_carries_the_tenant(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let db = f.tdb.db();
    let other_tenant = tenant(&f.tdb, "globex").await;
    install(&db, f.registry.clone(), other_tenant).await;
    let own = id(&f
        .create(&Actor::MIGRATE, "tools", json!({"name": "same"}))
        .await
        .unwrap()
        .record);
    let other = {
        let actor = Actor::MIGRATE;
        let request = Request::testing(&actor, None, None);
        let mut tx = begin(&db, other_tenant).await;
        let result = f
            .pipeline
            .create(
                &mut Tx::Tenant(&mut tx),
                &request,
                f.collection("tools"),
                crate::testing::body(json!({"name": "same"})),
            )
            .await;
        id(&f.finish(tx, result).await.unwrap().record)
    };

    let mut tx = begin(&db, f.tenant).await;
    sees_only_own_rows(&f, &mut tx, own, other, "with RLS").await;
    tx.rollback().await.unwrap();

    let mut tx = predicate_only_tx(&db, &scope(f.tenant), kn_db::NodeBinding::root("test"))
        .await
        .unwrap();
    let all: i64 = sqlx::query_scalar("SELECT count(*) FROM tool")
        .fetch_one(tx.conn())
        .await
        .unwrap();
    assert_eq!(all, 2, "the double turns RLS off");
    sees_only_own_rows(&f, &mut tx, own, other, "predicate only").await;
    tx.rollback().await.unwrap();
}

/// Spec p2/21 R5: no generic read selects a protected column, and no generic write names one.
#[sqlx::test(migrations = false)]
async fn a_read_never_selects_a_protected_column(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let mut collection = f.collection("tools").clone();
    for field in &mut collection.fields {
        if field.spec.name == "name" {
            field.spec.encrypted = true;
        }
    }
    let column = collection.field("name").unwrap().column.clone();
    let columns = row_json(&collection);
    assert!(!columns.contains(&format!("'{column}'")), "{columns}");
    assert!(stored_fields(&collection).all(|field| field.column != column));
}
