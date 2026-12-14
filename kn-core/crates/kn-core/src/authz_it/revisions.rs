//! P2/14 durable revision/outbox invariants on PostgreSQL with forced tenant RLS.

use super::*;
use core_events::authz;
use kn_db::SchemaName;
use kn_nats::EventContext;

struct Fixture {
    tdb: TestDatabase,
    db: Db,
    tenant: TenantId,
    scope: TenantScope,
    emitter: Emitter,
}

impl Fixture {
    async fn new(pool: PgPoolOptions, connect: PgConnectOptions) -> Self {
        let tdb = migrated(pool, connect).await;
        let db = tdb.db();
        let tenant = TenantId::generate();
        let schema = format!("t_{}", tenant.as_uuid().simple());
        let mut tx = db.begin_platform("test: authz tenant initialization").await.unwrap();
        tx.security_metadata_exclusive(tenant).await.unwrap();
        sqlx::query(
            "INSERT INTO tenant (id, slug, data_schema, name, edition, status, updated_at) \
            VALUES ($1, $2, $3, 'Test tenant', 'PROFESSIONAL', 'ACTIVE', now())",
        )
        .bind(tenant.as_uuid())
        .bind(format!("t-{}", tenant.as_uuid().simple()))
        .bind(&schema)
        .execute(tx.conn())
        .await
        .unwrap();
        tx.commit().await.unwrap();
        let scope = TenantScope::new(tenant, SchemaName::parse(&schema).unwrap());
        let emitter = crate::testing::emitter_on(&db).await;
        Self {
            tdb,
            db,
            tenant,
            scope,
            emitter,
        }
    }

    async fn revision(&self) -> i64 {
        let mut tx = self
            .db
            .begin_tenant_read(&self.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
        let revision = sqlx::query_scalar("SELECT revision FROM authz_revision WHERE tenant_id = $1")
            .bind(self.tenant.as_uuid())
            .fetch_one(tx.conn())
            .await
            .unwrap();
        tx.rollback().await.unwrap();
        revision
    }

    async fn events(&self) -> Vec<Value> {
        let mut admin = self.tdb.admin().await;
        sqlx::query_scalar("SELECT convert_from(payload, 'UTF8')::jsonb FROM outbox WHERE tenant_id = $1 ORDER BY seq")
            .bind(self.tenant.as_uuid())
            .fetch_all(&mut admin)
            .await
            .unwrap()
    }
}

fn context() -> EventContext {
    EventContext {
        correlation_id: None,
        user_id: None,
        org_node: None,
    }
}

#[sqlx::test(migrations = false)]
async fn revision_is_transactional_and_bumps_once_per_transaction(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    assert_eq!(f.revision().await, 0, "initialized before tenant becomes usable");
    let mut tx =
        f.db.begin_tenant(&f.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let _first = authz::changed(&f.emitter, &mut tx, &context(), "profiles")
        .await
        .unwrap()
        .unwrap();
    assert!(
        authz::changed(&f.emitter, &mut tx, &context(), "fields")
            .await
            .unwrap()
            .is_none()
    );
    tx.rollback().await.unwrap();
    assert_eq!(f.revision().await, 0);
    assert!(
        f.events().await.is_empty(),
        "rollback preserves neither revision nor notification"
    );

    let mut tx =
        f.db.begin_tenant(&f.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let first = authz::changed(&f.emitter, &mut tx, &context(), "profile-object-permissions")
        .await
        .unwrap()
        .unwrap();
    assert!(
        authz::changed(&f.emitter, &mut tx, &context(), "collections")
            .await
            .unwrap()
            .is_none()
    );
    f.emitter.outbox().commit(tx, vec![first]).await.unwrap();
    assert_eq!(f.revision().await, 1);
    let events = f.events().await;
    assert_eq!(events.len(), 1);
    assert_eq!(events[0]["tenantId"], f.tenant.as_uuid().to_string());
    assert_eq!(events[0]["payload"]["collection"], authz::AUTHZ_GENERATIONS);
    assert_eq!(events[0]["payload"]["version"], 1);
    assert_eq!(events[0]["payload"]["recordId"], f.tenant.as_uuid().to_string());
}

#[sqlx::test(migrations = false)]
async fn revision_serializes_concurrent_writers_in_commit_order(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let mut first =
        f.db.begin_tenant(&f.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    let receipt = authz::changed(&f.emitter, &mut first, &context(), "profiles")
        .await
        .unwrap()
        .unwrap();
    let db = f.db.clone();
    let scope = f.scope.clone();
    let emitter = f.emitter.clone();
    let (started, observed) = tokio::sync::oneshot::channel();
    let mut second = tokio::spawn(async move {
        let mut tx = db.begin_tenant(&scope, kn_db::NodeBinding::root("test")).await.unwrap();
        started.send(()).unwrap();
        let receipt = authz::changed(&emitter, &mut tx, &context(), "permissions")
            .await
            .unwrap()
            .unwrap();
        emitter.outbox().commit(tx, vec![receipt]).await.unwrap();
    });
    observed.await.unwrap();
    assert!(
        tokio::time::timeout(Duration::from_millis(50), &mut second)
            .await
            .is_err(),
        "second writer cannot pass the first row lock"
    );
    f.emitter.outbox().commit(first, vec![receipt]).await.unwrap();
    tokio::time::timeout(Duration::from_secs(5), second)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(f.revision().await, 2);
    let events = f.events().await;
    assert_eq!(
        events
            .iter()
            .map(|e| e["payload"]["version"].as_i64().unwrap())
            .collect::<Vec<_>>(),
        vec![1, 2]
    );
}

#[sqlx::test(migrations = false)]
async fn settings_do_not_bump_and_exhaustion_aborts_without_event(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let mut tx =
        f.db.begin_tenant(&f.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    assert!(
        authz::changed(&f.emitter, &mut tx, &context(), "setting-values")
            .await
            .unwrap()
            .is_none()
    );
    tx.commit().await.unwrap();
    assert_eq!(f.revision().await, 0);
    let mut tx =
        f.db.begin_tenant(&f.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    sqlx::query("UPDATE authz_revision SET revision = 9007199254740991 WHERE tenant_id = $1")
        .bind(f.tenant.as_uuid())
        .execute(tx.conn())
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let mut tx =
        f.db.begin_tenant(&f.scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    assert!(authz::changed(&f.emitter, &mut tx, &context(), "fields").await.is_err());
    tx.rollback().await.unwrap();
    assert_eq!(f.revision().await, 9007199254740991);
    assert!(f.events().await.is_empty());
}

#[sqlx::test(migrations = false)]
async fn package_platform_variant_covers_every_compiler_input(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    for (index, input) in [
        "profiles",
        "profile-system-permissions",
        "profile-object-permissions",
        "profile-field-permissions",
        "permissions",
        "collections",
        "fields",
        "field-types",
        "global-picklists",
        "validation-rules",
    ]
    .into_iter()
    .enumerate()
    {
        let mut tx =
            f.db.begin_platform("test: authorization input package write")
                .await
                .unwrap();
        let receipt = authz::changed_platform(&f.emitter, &mut tx, f.tenant, &context(), input)
            .await
            .unwrap()
            .unwrap();
        assert!(
            authz::changed_platform(&f.emitter, &mut tx, f.tenant, &context(), input)
                .await
                .unwrap()
                .is_none()
        );
        f.emitter.outbox().commit_platform(tx, vec![receipt]).await.unwrap();
        assert_eq!(f.revision().await, index as i64 + 1);
    }
    assert_eq!(f.events().await.len(), 10);
}
