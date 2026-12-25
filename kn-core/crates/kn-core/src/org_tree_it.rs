//! Integration tests of slice p9/01, the org tree (kn-dev spec p9/01 §6), on a migrated database
//! with core's hooks wired: the closure rows each write leaves, the tree lock, the root's rules
//! and the audit events. The spec names them `core_org_tree::it::…`; they live here because only
//! the core service has the migrations and the hooks wired together.
//!
//! R21: every repository test runs twice, for tenant `a` under row-level security and for tenant
//! `b` under `kn_db::testing::predicate_only_tx` (RLS off, the explicit predicate only), each
//! tenant's tree beside the other's.

#![allow(clippy::unwrap_used)]

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use core_metadata::loader::Loader;
use core_metadata::store::{Record, Tx};
use core_metadata::{Actor, Pipeline, Request, WriteError};
use core_model::SystemCollectionRegistry;
use core_outbox::Emitter;
use core_settings::TenantScopes as _;
use core_tenancy::provision::PROVISION_TX;
use core_tenancy::{NewTenant, Provisioner, TenantRegistry};
use kn_db::testing::TestDatabase;
use kn_db::{Db, TenantScope, TenantTx};
use serde_json::{Value, json};
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use uuid::Uuid;

use crate::tenancy::CoreSegments;
use crate::testing::{migrated_with, tenant_and_user};

mod assignments;
mod hop;
mod offboarding;
mod reach;

const PROVISIONING: Actor = Actor::Platform(core_metadata::PlatformWriter::TESTING);
const NODES: &str = core_org_tree::NODES;
const TYPES: &str = core_org_tree::TYPES;

/// How a tenant's transactions are opened.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    /// Row-level security on.
    Rls,
    /// RLS off: only the explicit tenant predicate isolates (R21).
    PredicateOnly,
}

/// A provisioned tenant: its scope, its root and its first admin.
#[derive(Clone)]
struct Tenant {
    scope: TenantScope,
    root: Uuid,
    actor: Actor,
    mode: Mode,
}

struct Fixture {
    tdb: TestDatabase,
    db: Db,
    registry: Arc<SystemCollectionRegistry>,
    pipeline: Pipeline,
    emitter: Emitter,
    a: Tenant,
    b: Tenant,
}

fn record(value: Value) -> Record {
    match value {
        Value::Object(map) => map.into_iter().collect(),
        other => panic!("not an object: {other}"),
    }
}

fn id_of(record: &Record) -> Uuid {
    crate::testing::parse_any(record["id"].as_str().unwrap()).unwrap()
}

/// The field errors of a refused write, as (field, code).
fn fields(error: &WriteError) -> Vec<(String, String)> {
    match error {
        WriteError::Validation(errors) | WriteError::Rule(errors) => errors
            .iter()
            .map(|e| (e.field.clone().unwrap_or_default(), e.code.clone().unwrap_or_default()))
            .collect(),
        other => panic!("not a field error: {other:?}"),
    }
}

fn conflict(error: &WriteError) -> &str {
    match error {
        WriteError::Conflict { code, .. } => code,
        other => panic!("not a conflict: {other:?}"),
    }
}

/// A platform setting value, written before the settings load.
fn platform_setting(key: &str, value: &str) -> String {
    format!(
        "DELETE FROM setting_platform_value WHERE key = '{key}'; \
         INSERT INTO setting_platform_value (id, scope, key, value, updated_at) \
         VALUES (gen_random_uuid(), 'platform', '{key}', '{value}', now());"
    )
}

impl Fixture {
    async fn new(pool: PgPoolOptions, connect: PgConnectOptions) -> Self {
        Self::with(pool, connect, None).await
    }

    /// The fixture after `sql` ran as the platform, before the settings load.
    async fn with(pool: PgPoolOptions, connect: PgConnectOptions, sql: Option<&str>) -> Self {
        let tdb = migrated_with(pool, connect, TEMPLATE, provision_both).await;
        if let Some(sql) = sql {
            tdb.run_as_platform(sql).await;
        }
        let db = tdb.db();
        let (registry, pipeline, emitter, _) = parts(&db).await;
        let a = provisioned(&tdb, &db, "tree-a", Mode::Rls).await;
        let b = provisioned(&tdb, &db, "tree-b", Mode::PredicateOnly).await;
        Self {
            tdb,
            db,
            registry,
            pipeline,
            emitter,
            a,
            b,
        }
    }

    /// Both tenants, one per mode (R21).
    fn tenants(&self) -> [Tenant; 2] {
        [self.a.clone(), self.b.clone()]
    }

    async fn begin(&self, t: &Tenant) -> TenantTx<'_> {
        match t.mode {
            Mode::Rls => self
                .db
                .begin_tenant(&t.scope, kn_db::NodeBinding::root("test"))
                .await
                .unwrap(),
            Mode::PredicateOnly => {
                kn_db::testing::predicate_only_tx(&self.db, &t.scope, kn_db::NodeBinding::root("test"))
                    .await
                    .unwrap()
            }
        }
    }

    async fn create_in(
        &self,
        tx: &mut TenantTx<'_>,
        t: &Tenant,
        collection: &str,
        body: Value,
    ) -> Result<core_metadata::Written, WriteError> {
        let request = Request::testing(&t.actor, None, None);
        let collection = self.registry.get(collection).unwrap();
        self.pipeline
            .create(&mut Tx::Tenant(tx), &request, collection, record(body))
            .await
    }

    async fn update_in(
        &self,
        tx: &mut TenantTx<'_>,
        t: &Tenant,
        collection: &str,
        id: Uuid,
        body: Value,
    ) -> Result<core_metadata::Written, WriteError> {
        let request = Request::testing(&t.actor, None, None);
        let collection = self.registry.get(collection).unwrap();
        self.pipeline
            .update(&mut Tx::Tenant(tx), &request, collection, id, record(body))
            .await
    }

    /// Runs `write` in its own transaction, committing what it wrote; a refusal rolls back.
    async fn commit(
        &self,
        mut tx: TenantTx<'_>,
        written: Result<core_metadata::Written, WriteError>,
    ) -> Result<Record, WriteError> {
        match written {
            Ok(written) => {
                self.emitter.outbox().commit(tx, written.pending).await.unwrap();
                Ok(written.record)
            }
            Err(e) => {
                let _ = sqlx::query("SELECT 1").execute(tx.conn()).await;
                tx.rollback().await.unwrap();
                Err(e)
            }
        }
    }

    async fn create(&self, t: &Tenant, collection: &str, body: Value) -> Result<Record, WriteError> {
        let mut tx = self.begin(t).await;
        let written = self.create_in(&mut tx, t, collection, body).await;
        self.commit(tx, written).await
    }

    async fn update(&self, t: &Tenant, collection: &str, id: Uuid, body: Value) -> Result<Record, WriteError> {
        let mut tx = self.begin(t).await;
        let written = self.update_in(&mut tx, t, collection, id, body).await;
        self.commit(tx, written).await
    }

    async fn delete(&self, t: &Tenant, collection: &str, id: Uuid) -> Result<(), WriteError> {
        let mut tx = self.begin(t).await;
        let request = Request::testing(&t.actor, None, None);
        let collection = self.registry.get(collection).unwrap();
        let written = self
            .pipeline
            .delete(&mut Tx::Tenant(&mut tx), &request, collection, id, true)
            .await;
        self.commit(tx, written).await.map(|_| ())
    }

    /// A node type whose parents are `parents`.
    async fn node_type(&self, t: &Tenant, name: &str, parents: &[&str]) -> Uuid {
        let body = json!({"name": name, "displayName": name, "allowedParents": parents});
        id_of(&self.create(t, TYPES, body).await.unwrap())
    }

    /// Every test's types: `region` under the root, `site` under a region, `team` under a
    /// region or a site.
    async fn types(&self, t: &Tenant) {
        self.node_type(t, "region", &["root"]).await;
        self.node_type(t, "site", &["region"]).await;
        self.node_type(t, "team", &["region", "site"]).await;
    }

    async fn node(&self, t: &Tenant, name: &str, node_type: &str, parent: Uuid) -> Uuid {
        let body = json!({"name": name, "nodeType": node_type, "parent": parent.to_string()});
        id_of(&self.create(t, NODES, body).await.unwrap())
    }

    /// The tenant's closure rows, (ancestor, descendant, depth), read as the platform.
    async fn closure(&self, t: &Tenant) -> BTreeSet<(Uuid, Uuid, i16)> {
        let mut admin = self.tdb.admin().await;
        sqlx::query_as("SELECT ancestor_id, descendant_id, depth FROM org_node_closure WHERE tenant_id = $1")
            .bind(t.scope.id().as_uuid())
            .fetch_all(&mut admin)
            .await
            .unwrap()
            .into_iter()
            .collect()
    }

    /// The transitive closure of the tenant's `parent_id` links, with depths (C7's oracle).
    async fn expected_closure(&self, t: &Tenant) -> BTreeSet<(Uuid, Uuid, i16)> {
        let mut admin = self.tdb.admin().await;
        sqlx::query_as(
            "WITH RECURSIVE up (ancestor_id, descendant_id, depth) AS ( \
               SELECT id, id, 0::smallint FROM org_node WHERE tenant_id = $1 \
               UNION ALL \
               SELECT n.parent_id, up.descendant_id, (up.depth + 1)::smallint \
               FROM up JOIN org_node n ON n.tenant_id = $1 AND n.id = up.ancestor_id \
               WHERE n.parent_id IS NOT NULL) \
             SELECT ancestor_id, descendant_id, depth FROM up",
        )
        .bind(t.scope.id().as_uuid())
        .fetch_all(&mut admin)
        .await
        .unwrap()
        .into_iter()
        .collect()
    }

    async fn assert_closure_exact(&self, t: &Tenant) {
        assert_eq!(self.closure(t).await, self.expected_closure(t).await, "{:?}", t.mode);
    }

    /// The tenant's audit events in core's audit queue, (event type, target id, details), in
    /// write order.
    async fn audits(&self, t: &Tenant) -> Vec<(String, Option<String>, Value)> {
        let mut admin = self.tdb.admin().await;
        let payloads: Vec<Value> = sqlx::query_scalar(
            "SELECT p FROM (SELECT created_at, seq, convert_from(payload, 'UTF8')::jsonb AS p FROM audit_queue.outbox \
             UNION ALL SELECT created_at, seq, convert_from(payload, 'UTF8')::jsonb FROM audit_queue.platform_outbox) q \
             WHERE p ->> 'tenantId' = $1::text ORDER BY created_at, seq",
        )
        .bind(t.scope.id().as_uuid())
        .fetch_all(&mut admin)
        .await
        .unwrap();
        payloads
            .iter()
            .filter(|e| e["eventType"].as_str().is_some_and(|t| t.starts_with("org-node.")))
            .map(|e| {
                (
                    e["eventType"].as_str().unwrap().to_owned(),
                    e["payload"]["target"]["id"].as_str().map(str::to_owned),
                    e["payload"]["details"].clone(),
                )
            })
            .collect()
    }
}

async fn provision(db: &Db, provisioner: &Provisioner, emitter: &Emitter, slug: &str) {
    let new = NewTenant {
        slug: slug.to_owned(),
        name: format!("Tenant {slug}"),
        edition: Some("ENTERPRISE".into()),
        admin_email: format!("admin@{slug}.example.com"),
        admin_first_name: Some("Ada".into()),
        admin_last_name: None,
    };
    let mut tx = db.begin_platform(PROVISION_TX).await.unwrap();
    let done = provisioner.provision(&mut tx, &PROVISIONING, None, new).await.unwrap();
    emitter.outbox().commit_platform(tx, done.pending).await.unwrap();
}

/// Core's write path on `db`, as the fixture and its template use it.
async fn parts(db: &Db) -> (Arc<SystemCollectionRegistry>, Pipeline, Emitter, Provisioner) {
    let settings = crate::settings::over(db, &TenantRegistry::new(db.clone()));
    settings.load().await.unwrap();
    let registry = Arc::new(crate::wiring::registry().unwrap());
    let hooks = crate::wiring::hooks(&registry, &settings, &crate::testing::grants_on(db)).unwrap();
    let emitter = crate::testing::emitter_on(db).await;
    let pipeline = Pipeline::new(registry.clone(), Arc::new(hooks), emitter.clone());
    let loader = Loader::new(registry.clone(), emitter.clone());
    let provisioner = Provisioner::new(pipeline.clone(), loader, settings, Arc::new(CoreSegments::new(None)));
    (registry, pipeline, emitter, provisioner)
}

/// The name of the template [`provision_both`] builds.
const TEMPLATE: &str = "org_tree_it two tenants";

/// `tree-a` and `tree-b` provisioned on `tdb`.
async fn provision_both(tdb: &TestDatabase) {
    let db = tdb.db();
    let (_, _, emitter, provisioner) = parts(&db).await;
    provision(&db, &provisioner, &emitter, "tree-a").await;
    provision(&db, &provisioner, &emitter, "tree-b").await;
}

/// The tenant `slug` of a copy of [`provision_both`]'s template.
async fn provisioned(tdb: &TestDatabase, db: &Db, slug: &str, mode: Mode) -> Tenant {
    let (id, admin) = tenant_and_user(tdb, slug, &format!("admin@{slug}.example.com")).await;
    let scope = TenantRegistry::new(db.clone()).scope(id).await.unwrap().unwrap();
    Tenant {
        scope,
        root: id.as_uuid(),
        actor: Actor::User {
            tenant_id: id,
            user_id: admin,
            via: None,
            credential: Default::default(),
        },
        mode,
    }
}
/// Builds this fixture's template database. CI's core shards run every `builds_the_template` side
/// by side before the suite (`warm_filter` in `monorepo/affects.toml`), so no other test waits for
/// one.
#[sqlx::test(migrations = false)]
async fn builds_the_template(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = migrated_with(pool, connect, TEMPLATE, provision_both).await;
    for slug in ["tree-a", "tree-b"] {
        tenant_and_user(&tdb, slug, &format!("admin@{slug}.example.com")).await;
    }
}

/// R10: a create writes the node's closure rows: itself at 0 and each ancestor at its distance.
#[sqlx::test(migrations = false)]
async fn create_writes_its_closure_rows(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    for t in f.tenants() {
        f.types(&t).await;
        let region = f.node(&t, "North", "region", t.root).await;
        let site = f.node(&t, "Oslo", "site", region).await;
        let team = f.node(&t, "Ops", "team", site).await;
        let closure = f.closure(&t).await;
        for row in [
            (t.root, t.root, 0),
            (region, region, 0),
            (t.root, region, 1),
            (site, site, 0),
            (region, site, 1),
            (t.root, site, 2),
            (team, team, 0),
            (site, team, 1),
            (region, team, 2),
            (t.root, team, 3),
        ] {
            assert!(closure.contains(&row), "{:?}: {row:?} in {closure:?}", t.mode);
        }
        assert_eq!(closure.len(), 10, "{:?}", t.mode);
    }
    // Each tenant's rows are its own: neither tree names the other's nodes.
    let a: BTreeSet<Uuid> = f.closure(&f.a).await.iter().map(|r| r.1).collect();
    let b: BTreeSet<Uuid> = f.closure(&f.b).await.iter().map(|r| r.1).collect();
    assert!(a.is_disjoint(&b));
}

/// R7: no actor creates a root through the pipeline: a user and the platform are refused, with
/// or without a parent.
#[sqlx::test(migrations = false)]
async fn no_actor_creates_a_root_through_the_pipeline(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let t = f.a.clone();
    let platform = Tenant {
        actor: Actor::Platform(core_metadata::PlatformWriter::TESTING),
        ..t.clone()
    };
    for actor in [&t, &platform] {
        let no_parent = f
            .create(actor, NODES, json!({"name": "Another", "nodeType": "root"}))
            .await
            .unwrap_err();
        assert_eq!(fields(&no_parent), [("nodeType".into(), "rootTypeReserved".into())]);
        let under_root = f
            .create(
                actor,
                NODES,
                json!({"name": "Another", "nodeType": "root", "parent": t.root.to_string()}),
            )
            .await
            .unwrap_err();
        assert_eq!(fields(&under_root), [("nodeType".into(), "rootTypeReserved".into())]);
    }
    f.types(&t).await;
    let orphan = f
        .create(&t, NODES, json!({"name": "Orphan", "nodeType": "region"}))
        .await
        .unwrap_err();
    assert_eq!(fields(&orphan), [("parent".into(), "required".into())]);
    let mut admin = f.tdb.admin().await;
    let roots: i64 = sqlx::query_scalar("SELECT count(*) FROM org_node WHERE tenant_id = $1 AND parent_id IS NULL")
        .bind(t.root)
        .fetch_one(&mut admin)
        .await
        .unwrap();
    assert_eq!(roots, 1);
}

/// R9: every refusal of the root is `ORG_NODE_ROOT`, before any other check: a move, a retype, a
/// suspension and a delete; a rename is allowed.
#[sqlx::test(migrations = false)]
async fn root_errors_come_first(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    for t in f.tenants() {
        f.types(&t).await;
        let region = f.node(&t, "North", "region", t.root).await;
        for body in [
            // A move under its own child is also a cycle, an unknown type also a reference error.
            json!({"parent": region.to_string()}),
            json!({"nodeType": "no-such-type"}),
            json!({"nodeType": "region"}),
            json!({"status": "SUSPENDED"}),
        ] {
            let refused = f.update(&t, NODES, t.root, body.clone()).await.unwrap_err();
            assert_eq!(conflict(&refused), core_org_tree::ORG_NODE_ROOT, "{body}");
        }
        let refused = f.delete(&t, NODES, t.root).await.unwrap_err();
        assert_eq!(conflict(&refused), core_org_tree::ORG_NODE_ROOT);
        let renamed = f
            .update(&t, NODES, t.root, json!({"name": "Renamed", "parent": null}))
            .await
            .unwrap();
        assert_eq!(renamed["name"], "Renamed");
        f.assert_closure_exact(&t).await;
    }
}

/// R11, C7: a move rewrites only closure rows: no record and no descendant's `org_node` row
/// changes, and the closure is again the transitive closure of `parent`.
#[sqlx::test(migrations = false)]
async fn move_rewrites_only_closure_rows(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    for t in f.tenants() {
        f.types(&t).await;
        let north = f.node(&t, "North", "region", t.root).await;
        let south = f.node(&t, "South", "region", t.root).await;
        let site = f.node(&t, "Oslo", "site", north).await;
        let team = f.node(&t, "Ops", "team", site).await;
        let mut admin = f.tdb.admin().await;
        const ROWS: &str = "SELECT id, parent_id, node_type, updated_at::text FROM org_node \
                            WHERE tenant_id = $1 AND id <> $2 ORDER BY id";
        async fn rows(
            admin: &mut sqlx::PgConnection,
            tenant: Uuid,
            moved: Uuid,
        ) -> Vec<(Uuid, Option<Uuid>, String, String)> {
            sqlx::query_as(ROWS)
                .bind(tenant)
                .bind(moved)
                .fetch_all(admin)
                .await
                .unwrap()
        }
        let before = rows(&mut admin, t.root, site).await;
        f.update(&t, NODES, site, json!({"parent": south.to_string()}))
            .await
            .unwrap();
        assert_eq!(rows(&mut admin, t.root, site).await, before, "{:?}", t.mode);
        let parent: Uuid = sqlx::query_scalar("SELECT parent_id FROM org_node WHERE id = $1")
            .bind(site)
            .fetch_one(&mut admin)
            .await
            .unwrap();
        assert_eq!(parent, south);
        let closure = f.closure(&t).await;
        assert!(closure.contains(&(south, team, 2)));
        assert!(!closure.iter().any(|r| r.0 == north && r.1 == team));
        f.assert_closure_exact(&t).await;
    }
}

/// R11, C11: a move under the node itself or one of its descendants is `HIERARCHY_CYCLE`.
#[sqlx::test(migrations = false)]
async fn a_move_into_its_subtree_is_a_cycle(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let t = f.a.clone();
    f.node_type(&t, "unit", &["root", "unit"]).await;
    let top = f.node(&t, "Top", "unit", t.root).await;
    let middle = f.node(&t, "Middle", "unit", top).await;
    let bottom = f.node(&t, "Bottom", "unit", middle).await;
    for parent in [top, middle, bottom] {
        let refused = f
            .update(&t, NODES, top, json!({"parent": parent.to_string()}))
            .await
            .unwrap_err();
        assert_eq!(fields(&refused), [("parent".into(), "HIERARCHY_CYCLE".into())]);
    }
    f.assert_closure_exact(&t).await;
}

/// R16: a move checks the depth of the moved subtree's deepest node, not only the node's own.
#[sqlx::test(migrations = false)]
async fn move_checks_the_deepest_descendant(pool: PgPoolOptions, connect: PgConnectOptions) {
    let sql = platform_setting(core_org_tree::MAX_DEPTH, "3");
    let f = Fixture::with(pool, connect, Some(&sql)).await;
    for t in f.tenants() {
        f.node_type(&t, "unit", &["root", "unit"]).await;
        let a1 = f.node(&t, "A1", "unit", t.root).await;
        let a2 = f.node(&t, "A2", "unit", a1).await;
        let b1 = f.node(&t, "B1", "unit", t.root).await;
        let b2 = f.node(&t, "B2", "unit", b1).await;
        let _b3 = f.node(&t, "B3", "unit", b2).await;
        // At the cap: a fourth level is refused.
        let refused = f
            .create(
                &t,
                NODES,
                json!({"name": "Deep", "nodeType": "unit", "parent": _b3.to_string()}),
            )
            .await
            .unwrap_err();
        assert_eq!(conflict(&refused), "QUOTA_EXCEEDED");
        // A2 alone would sit at depth 3 under B2, but B1's subtree (B1, B2, B3) under A2 reaches 5.
        f.update(&t, NODES, a2, json!({"parent": b2.to_string()}))
            .await
            .unwrap();
        let refused = f
            .update(&t, NODES, b1, json!({"parent": a1.to_string()}))
            .await
            .unwrap_err();
        assert_eq!(conflict(&refused), "QUOTA_EXCEEDED");
        f.assert_closure_exact(&t).await;
    }
}

/// R13: only a leaf is deleted, and its closure rows go with it.
#[sqlx::test(migrations = false)]
async fn delete_removes_the_closure_rows(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    for t in f.tenants() {
        f.types(&t).await;
        let region = f.node(&t, "North", "region", t.root).await;
        let site = f.node(&t, "Oslo", "site", region).await;
        let refused = f.delete(&t, NODES, region).await.unwrap_err();
        assert_eq!(conflict(&refused), core_org_tree::ORG_NODE_HAS_CHILDREN);
        f.delete(&t, NODES, site).await.unwrap();
        let closure = f.closure(&t).await;
        assert!(!closure.iter().any(|r| r.0 == site || r.1 == site), "{:?}", t.mode);
        f.delete(&t, NODES, region).await.unwrap();
        assert_eq!(f.closure(&t).await, BTreeSet::from([(t.root, t.root, 0)]));
    }
}

/// R14: a node is effectively suspended when it or an ancestor is `SUSPENDED`.
#[sqlx::test(migrations = false)]
async fn effectively_suspended_follows_ancestors(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    for t in f.tenants() {
        f.types(&t).await;
        let region = f.node(&t, "North", "region", t.root).await;
        let site = f.node(&t, "Oslo", "site", region).await;
        let other = f.node(&t, "South", "region", t.root).await;
        f.update(&t, NODES, region, json!({"status": "SUSPENDED"}))
            .await
            .unwrap();
        // A suspended node still takes children.
        let team = f.node(&t, "Ops", "team", site).await;
        let mut tx = f.begin(&t).await;
        for (node, suspended) in [
            (t.root, false),
            (region, true),
            (site, true),
            (team, true),
            (other, false),
        ] {
            assert_eq!(
                core_org_tree::effectively_suspended(&mut tx, node).await.unwrap(),
                suspended,
                "{:?}",
                t.mode
            );
        }
        tx.rollback().await.unwrap();
        f.update(&t, NODES, region, json!({"status": "ACTIVE"})).await.unwrap();
        let mut tx = f.begin(&t).await;
        assert!(!core_org_tree::effectively_suspended(&mut tx, team).await.unwrap());
        tx.rollback().await.unwrap();
    }
    // Another tenant's node is not suspended here: it is not found.
    let foreign = f.node(&f.b, "Foreign", "region", f.b.root).await;
    f.update(&f.b, NODES, foreign, json!({"status": "SUSPENDED"}))
        .await
        .unwrap();
    let mut tx = f.begin(&f.a).await;
    assert!(!core_org_tree::effectively_suspended(&mut tx, foreign).await.unwrap());
    tx.rollback().await.unwrap();
}

/// R4: narrowing a type's allowed parents keeps the nodes already placed; only later creates
/// and moves are judged by the new list.
#[sqlx::test(migrations = false)]
async fn a_narrowed_type_keeps_placed_nodes(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    for t in f.tenants() {
        f.types(&t).await;
        let region = f.node(&t, "North", "region", t.root).await;
        let team = f.node(&t, "Ops", "team", region).await;
        let team_type = {
            let mut admin = f.tdb.admin().await;
            sqlx::query_scalar::<_, Uuid>("SELECT id FROM org_node_type WHERE tenant_id = $1 AND name = 'team'")
                .bind(t.root)
                .fetch_one(&mut admin)
                .await
                .unwrap()
        };
        f.update(&t, TYPES, team_type, json!({"allowedParents": ["site"]}))
            .await
            .unwrap();
        // The placed team stays, and a rename of it is not judged again.
        f.update(&t, NODES, team, json!({"name": "Operations"})).await.unwrap();
        let refused = f
            .create(
                &t,
                NODES,
                json!({"name": "Sales", "nodeType": "team", "parent": region.to_string()}),
            )
            .await
            .unwrap_err();
        assert_eq!(fields(&refused), [("parent".into(), "parentTypeNotAllowed".into())]);
        f.assert_closure_exact(&t).await;
    }
}

/// R22: each write audits once, as the platform's events name it, with no provider text: a
/// create, a rename, an `externalKey` change, a `PATCH` that moves and retypes, a suspension and
/// a delete.
#[sqlx::test(migrations = false)]
async fn each_write_audits_once_without_provider_text(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let t = f.a.clone();
    f.types(&t).await;
    let north = f.node(&t, "North", "region", t.root).await;
    let south = f.node(&t, "South", "region", t.root).await;
    let site = f.node(&t, "Oslo", "site", north).await;
    f.update(&t, NODES, site, json!({"name": "Bergen"})).await.unwrap();
    f.update(&t, NODES, site, json!({"externalKey": "NO-BGO"}))
        .await
        .unwrap();
    f.update(
        &t,
        NODES,
        site,
        json!({"parent": south.to_string(), "nodeType": "team"}),
    )
    .await
    .unwrap();
    f.update(&t, NODES, site, json!({"status": "SUSPENDED"})).await.unwrap();
    f.delete(&t, NODES, site).await.unwrap();
    let audits = f.audits(&t).await;
    let root = t.root.to_string();
    let site_id = site.to_string();
    let north_id = north.to_string();
    let south_id = south.to_string();
    let of_site: Vec<(String, Value)> = audits
        .iter()
        .filter(|(_, target, _)| target.as_deref() == Some(site_id.as_str()))
        .map(|(event, _, details)| (event.clone(), details.clone()))
        .collect();
    assert_eq!(
        of_site,
        [
            (
                "org-node.created".into(),
                json!({"parentId": north_id, "nodeType": "site"})
            ),
            ("org-node.updated".into(), json!({"fields": ["name"]})),
            ("org-node.updated".into(), json!({"fields": ["externalKey"]})),
            (
                "org-node.moved".into(),
                json!({"oldParentId": north_id, "newParentId": south_id, "movedNodes": 1})
            ),
            ("org-node.retyped".into(), json!({"oldType": "site", "newType": "team"})),
            (
                "org-node.status-changed".into(),
                json!({"oldStatus": "ACTIVE", "newStatus": "SUSPENDED"})
            ),
            (
                "org-node.deleted".into(),
                json!({"parentId": south_id, "nodeType": "team"})
            ),
        ]
    );
    // The root's own creation, at provisioning, names no parent.
    let rooted: Vec<&Value> = audits
        .iter()
        .filter(|(event, target, _)| event == "org-node.created" && target.as_deref() == Some(root.as_str()))
        .map(|(_, _, details)| details)
        .collect();
    assert_eq!(rooted, [&json!({"parentId": null, "nodeType": "root"})]);
    // No event carries a name or a description (the tenant's own text).
    for (event, _, details) in &audits {
        let text = details.to_string();
        assert!(!text.contains("Oslo") && !text.contains("Bergen"), "{event}: {text}");
    }
}

/// R19: a reader's snapshot sees one closure: before the move or after it, never a mix.
#[sqlx::test(migrations = false)]
async fn a_move_is_atomic_to_readers(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let t = f.a.clone();
    f.types(&t).await;
    let north = f.node(&t, "North", "region", t.root).await;
    let south = f.node(&t, "South", "region", t.root).await;
    let site = f.node(&t, "Oslo", "site", north).await;
    let team = f.node(&t, "Ops", "team", site).await;
    let reader_sql = "SELECT ancestor_id FROM org_node_closure WHERE tenant_id = $1 AND descendant_id = $2 \
                      ORDER BY depth";
    let mut writer = f.begin(&t).await;
    let written = f
        .update_in(&mut writer, &t, NODES, site, json!({"parent": south.to_string()}))
        .await
        .unwrap();
    // The move is written but not committed: a reader sees the old closure whole.
    let mut reader = f.begin(&t).await;
    let seen: Vec<Uuid> = sqlx::query_scalar(reader_sql)
        .bind(t.root)
        .bind(team)
        .fetch_all(reader.conn())
        .await
        .unwrap();
    assert_eq!(seen, [team, site, north, t.root]);
    f.emitter.outbox().commit(writer, written.pending).await.unwrap();
    let seen: Vec<Uuid> = sqlx::query_scalar(reader_sql)
        .bind(t.root)
        .bind(team)
        .fetch_all(reader.conn())
        .await
        .unwrap();
    assert_eq!(seen, [team, site, south, t.root]);
    reader.rollback().await.unwrap();
}

/// R17: two node writes of one tenant serialize on its tree lock; another tenant's do not wait.
#[sqlx::test(migrations = false)]
async fn node_writes_serialize_on_the_tree_lock(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Arc::new(Fixture::new(pool, connect).await);
    for t in f.tenants() {
        f.types(&t).await;
    }
    let t = f.a.clone();
    let mut first = f.begin(&t).await;
    let held = f
        .create_in(
            &mut first,
            &t,
            NODES,
            json!({"name": "First", "nodeType": "region", "parent": t.root.to_string()}),
        )
        .await
        .unwrap();
    let second = {
        let f = f.clone();
        let t = t.clone();
        tokio::spawn(async move {
            f.create(
                &t,
                NODES,
                json!({"name": "Second", "nodeType": "region", "parent": t.root.to_string()}),
            )
            .await
            .map(|r| id_of(&r))
        })
    };
    // Another tenant writes its tree meanwhile.
    tokio::time::timeout(Duration::from_secs(5), f.node(&f.b, "Elsewhere", "region", f.b.root))
        .await
        .expect("another tenant's write does not wait");
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!second.is_finished(), "the second write waits on the tree lock");
    f.emitter.outbox().commit(first, held.pending).await.unwrap();
    second.await.unwrap().unwrap();
    f.assert_closure_exact(&t).await;
}

/// R17: a write of another collection never waits on the tree lock.
#[sqlx::test(migrations = false)]
async fn record_writes_never_wait_on_the_tree_lock(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let t = f.a.clone();
    f.types(&t).await;
    let mut holder = f.begin(&t).await;
    f.create_in(
        &mut holder,
        &t,
        NODES,
        json!({"name": "Held", "nodeType": "region", "parent": t.root.to_string()}),
    )
    .await
    .unwrap();
    tokio::time::timeout(Duration::from_secs(5), f.node_type(&t, "branch", &["region"]))
        .await
        .expect("a type write does not take the tree lock");
    holder.rollback().await.unwrap();
}

/// R17: a rename of an ancestor and a create under it, in either order, do not deadlock: each
/// takes the tree lock before any row lock.
#[sqlx::test(migrations = false)]
async fn renaming_an_ancestor_while_a_child_is_created_does_not_deadlock(
    pool: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let f = Arc::new(Fixture::new(pool, connect).await);
    let t = f.a.clone();
    f.types(&t).await;
    let region = f.node(&t, "North", "region", t.root).await;
    for rename_first in [true, false] {
        let mut first = f.begin(&t).await;
        let held = if rename_first {
            f.update_in(&mut first, &t, NODES, region, json!({"name": "Renamed"}))
                .await
        } else {
            f.create_in(
                &mut first,
                &t,
                NODES,
                json!({"name": "Child", "nodeType": "site", "parent": region.to_string()}),
            )
            .await
        }
        .unwrap();
        let second = {
            let f = f.clone();
            let t = t.clone();
            tokio::spawn(async move {
                if rename_first {
                    f.create(
                        &t,
                        NODES,
                        json!({"name": "Child2", "nodeType": "site", "parent": region.to_string()}),
                    )
                    .await
                } else {
                    f.update(&t, NODES, region, json!({"name": "Renamed again"})).await
                }
            })
        };
        tokio::time::sleep(Duration::from_millis(200)).await;
        f.emitter.outbox().commit(first, held.pending).await.unwrap();
        tokio::time::timeout(Duration::from_secs(10), second)
            .await
            .expect("no deadlock")
            .unwrap()
            .unwrap();
    }
    f.assert_closure_exact(&t).await;
}

/// R17, C3: a write that waits past `org-tree.lock-timeout-ms` fails with `LockTimeout`
/// (`503 DATABASE_BUSY`), and the holder's write is not disturbed.
#[sqlx::test(migrations = false)]
async fn a_lock_timeout_is_database_busy(pool: PgPoolOptions, connect: PgConnectOptions) {
    let sql = platform_setting(core_org_tree::LOCK_TIMEOUT_KEY, "200");
    let f = Fixture::with(pool, connect, Some(&sql)).await;
    let t = f.a.clone();
    f.types(&t).await;
    let mut holder = f.begin(&t).await;
    let held = f
        .create_in(
            &mut holder,
            &t,
            NODES,
            json!({"name": "Held", "nodeType": "region", "parent": t.root.to_string()}),
        )
        .await
        .unwrap();
    let refused = tokio::time::timeout(
        Duration::from_secs(5),
        f.create(
            &t,
            NODES,
            json!({"name": "Late", "nodeType": "region", "parent": t.root.to_string()}),
        ),
    )
    .await
    .expect("the wait is bounded")
    .unwrap_err();
    assert!(
        matches!(refused, WriteError::Db(kn_db::DbError::LockTimeout)),
        "{refused:?}"
    );
    f.emitter.outbox().commit(holder, held.pending).await.unwrap();
    f.assert_closure_exact(&t).await;
}

/// R18: two moves that would make a cycle together (`A` under `B`, `B` under `A`) never both
/// commit: the second, judged under the lock after the first committed, is refused.
#[sqlx::test(migrations = false)]
async fn concurrent_moves_never_make_a_cycle(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Arc::new(Fixture::new(pool, connect).await);
    let t = f.a.clone();
    f.node_type(&t, "unit", &["root", "unit"]).await;
    let a = f.node(&t, "A", "unit", t.root).await;
    let b = f.node(&t, "B", "unit", t.root).await;
    let mut first = f.begin(&t).await;
    let held = f
        .update_in(&mut first, &t, NODES, a, json!({"parent": b.to_string()}))
        .await
        .unwrap();
    let second = {
        let f = f.clone();
        let t = t.clone();
        tokio::spawn(async move { f.update(&t, NODES, b, json!({"parent": a.to_string()})).await })
    };
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!second.is_finished());
    f.emitter.outbox().commit(first, held.pending).await.unwrap();
    let refused = second.await.unwrap().unwrap_err();
    assert_eq!(fields(&refused), [("parent".into(), "HIERARCHY_CYCLE".into())]);
    f.assert_closure_exact(&t).await;
}

/// R18: concurrent movers, creators, retypers, renamers and deleters through the pipeline with
/// the bound hooks, while readers check R19; then the closure is exactly the transitive closure
/// of `parent`. Ten minutes and at least 2,000 moves: nightly only.
#[sqlx::test(migrations = false)]
#[ignore = "a ten-minute stress run (nightly)"]
async fn stress_keeps_the_closure_exact(pool: PgPoolOptions, connect: PgConnectOptions) {
    let sql = platform_setting(core_org_tree::MAX_DEPTH, "12");
    let f = Arc::new(Fixture::with(pool, connect, Some(&sql)).await);
    let t = f.a.clone();
    f.node_type(&t, "unit", &["root", "unit"]).await;
    f.node_type(&t, "leaf", &["unit"]).await;
    let mut seed = Vec::new();
    for i in 0..40 {
        let parent = if i < 4 { t.root } else { seed[i % seed.len()] };
        seed.push(f.node(&t, &format!("U{i}"), "unit", parent).await);
    }
    let units = Arc::new(seed);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(600);
    let moves = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let mut workers = tokio::task::JoinSet::new();
    let pick = |n: usize, salt: u64| (Uuid::now_v7().as_u128() as u64 ^ salt) as usize % n;
    for w in 0..4u64 {
        let (f, t, units, moves) = (f.clone(), t.clone(), units.clone(), moves.clone());
        workers.spawn(async move {
            while tokio::time::Instant::now() < deadline {
                let node = units[pick(units.len(), w)];
                let parent = units[pick(units.len(), w + 7)];
                if f.update(&t, NODES, node, json!({"parent": parent.to_string()}))
                    .await
                    .is_ok()
                {
                    moves.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                }
            }
        });
    }
    for w in 0..4u64 {
        let (f, t, units) = (f.clone(), t.clone(), units.clone());
        workers.spawn(async move {
            let mut leaves = Vec::new();
            while tokio::time::Instant::now() < deadline {
                let parent = units[pick(units.len(), w + 13)];
                let body = json!({"name": "L", "nodeType": "leaf", "parent": parent.to_string()});
                if let Ok(r) = f.create(&t, NODES, body).await {
                    leaves.push(id_of(&r));
                }
                if let Some(&leaf) = leaves.last() {
                    let _ = f.update(&t, NODES, leaf, json!({"nodeType": "unit"})).await;
                    let _ = f.update(&t, NODES, leaf, json!({"nodeType": "leaf"})).await;
                }
            }
        });
    }
    for w in 0..2u64 {
        let (f, t, units) = (f.clone(), t.clone(), units.clone());
        workers.spawn(async move {
            while tokio::time::Instant::now() < deadline {
                let node = units[pick(units.len(), w + 21)];
                let _ = f.update(&t, NODES, node, json!({"name": format!("R{w}")})).await;
            }
        });
    }
    for _ in 0..2 {
        let (f, t) = (f.clone(), t.clone());
        workers.spawn(async move {
            while tokio::time::Instant::now() < deadline {
                let mut admin = f.tdb.admin().await;
                let leaf: Option<Uuid> =
                    sqlx::query_scalar("SELECT id FROM org_node WHERE tenant_id = $1 AND node_type = 'leaf' LIMIT 1")
                        .bind(t.root)
                        .fetch_optional(&mut admin)
                        .await
                        .unwrap();
                if let Some(leaf) = leaf {
                    let _ = f.delete(&t, NODES, leaf).await;
                }
            }
        });
    }
    for _ in 0..8 {
        let (f, t) = (f.clone(), t.clone());
        workers.spawn(async move {
            while tokio::time::Instant::now() < deadline {
                // R19: in one snapshot, every node has exactly one closure row per ancestor
                // level, from 0 to its depth.
                let mut tx = f.begin(&t).await;
                let broken: i64 = sqlx::query_scalar(
                    "SELECT count(*) FROM (SELECT descendant_id FROM org_node_closure \
                     WHERE tenant_id = $1 GROUP BY descendant_id \
                     HAVING count(*) <> max(depth) + 1 OR count(DISTINCT depth) <> count(*)) x",
                )
                .bind(t.root)
                .fetch_one(tx.conn())
                .await
                .unwrap();
                tx.rollback().await.unwrap();
                assert_eq!(broken, 0, "a reader saw a torn closure");
            }
        });
    }
    while let Some(done) = workers.join_next().await {
        done.unwrap();
    }
    assert!(moves.load(std::sync::atomic::Ordering::Relaxed) >= 2_000);
    f.assert_closure_exact(&t).await;
}

/// R7: provisioning writes the tenant's root in the same transaction: its id is the tenant id,
/// its type `root`, its name the tenant's, `ACTIVE`, with its one closure row.
#[sqlx::test(migrations = false)]
async fn provisioning_creates_the_root(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    for t in f.tenants() {
        let mut admin = f.tdb.admin().await;
        let root: (Uuid, Option<Uuid>, String, String, String) =
            sqlx::query_as("SELECT id, parent_id, node_type, name, status FROM org_node WHERE tenant_id = $1")
                .bind(t.root)
                .fetch_one(&mut admin)
                .await
                .unwrap();
        let slug = if t.mode == Mode::Rls { "tree-a" } else { "tree-b" };
        assert_eq!(
            root,
            (t.root, None, "root".into(), format!("Tenant {slug}"), "ACTIVE".into())
        );
        assert_eq!(f.closure(&t).await, BTreeSet::from([(t.root, t.root, 0)]));
    }
}

/// The tenants' roots, as (tenant, root count).
async fn root_counts(f: &Fixture) -> Vec<(Uuid, i64)> {
    let mut admin = f.tdb.admin().await;
    sqlx::query_as(
        "SELECT t.id, (SELECT count(*) FROM org_node n WHERE n.tenant_id = t.id AND n.parent_id IS NULL) \
         FROM tenant t WHERE t.id IN ($1, $2) ORDER BY t.id = $1 DESC",
    )
    .bind(f.a.root)
    .bind(f.b.root)
    .fetch_all(&mut admin)
    .await
    .unwrap()
}

/// R8: `create-org-tree-roots` gives every tenant without a root its root, skips a
/// `DECOMMISSIONED` tenant, and a second run writes nothing.
#[sqlx::test(migrations = false)]
async fn create_org_tree_roots_is_idempotent(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    // Both tenants as a tenant from before the slice: no root, no closure row (and no
    // assignment, kn-dev spec p9/02); `b` decommissioned.
    let mut admin = f.tdb.admin().await;
    for statement in [
        "SELECT kn_test.pre_slice($1), kn_test.pre_slice($2)",
        "DELETE FROM org_node_closure WHERE tenant_id IN ($1, $2)",
        "DELETE FROM org_node WHERE tenant_id IN ($1, $2)",
    ] {
        sqlx::query(statement)
            .bind(f.a.root)
            .bind(f.b.root)
            .execute(&mut admin)
            .await
            .unwrap();
    }
    sqlx::query("UPDATE tenant SET status = 'DECOMMISSIONED' WHERE id = $1")
        .bind(f.b.root)
        .execute(&mut admin)
        .await
        .unwrap();
    let lines = std::sync::Mutex::new(Vec::new());
    let out = |line: &str| lines.lock().unwrap().push(line.to_owned());
    crate::migrate::org_tree::create_roots(&f.db, &out).await.unwrap();
    assert_eq!(root_counts(&f).await, [(f.a.root, 1), (f.b.root, 0)]);
    assert_eq!(f.closure(&f.a).await, BTreeSet::from([(f.a.root, f.a.root, 0)]));
    assert_eq!(lines.lock().unwrap().len(), 1);
    let created: Vec<_> = f
        .audits(&f.a)
        .await
        .into_iter()
        .filter(|(event, target, _)| event == "org-node.created" && target.as_deref() == Some(&*f.a.root.to_string()))
        .collect();
    // Provisioning's, then the step's.
    assert_eq!(created.len(), 2, "{created:?}");

    crate::migrate::org_tree::create_roots(&f.db, &out).await.unwrap();
    assert_eq!(root_counts(&f).await, [(f.a.root, 1), (f.b.root, 0)]);
    assert_eq!(lines.lock().unwrap().len(), 1, "a second run writes nothing");
}

/// C6: `rewrite-tenant-isolation` rewrites a tenant data schema's old-form policies, one tenant
/// per transaction, and a second run rewrites nothing.
#[sqlx::test(migrations = false)]
async fn rewrite_tenant_isolation_is_idempotent(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    // A user table in each tenant's data schema, through kn-db's DDL session.
    for t in f.tenants() {
        let mut tx =
            f.db.begin_tenant(&t.scope, kn_db::NodeBinding::root("test"))
                .await
                .unwrap();
        let mut ddl = tx.ddl(Duration::from_secs(5)).await.unwrap();
        for op in [
            kn_db::DdlOp::CreateSchema,
            kn_db::DdlOp::CreateTable {
                table: "widgets".into(),
            },
            kn_db::DdlOp::EnableRls {
                table: "widgets".into(),
            },
            kn_db::DdlOp::CreatePolicy {
                table: "widgets".into(),
            },
        ] {
            ddl.apply(&op).await.unwrap();
        }
        ddl.finish().await.unwrap();
        tx.commit().await.unwrap();
    }
    let mut admin = f.tdb.admin().await;
    let schemas: Vec<String> = sqlx::query_scalar(
        "SELECT DISTINCT schemaname::text FROM pg_policies WHERE policyname = 'tenant_isolation' \
         AND schemaname LIKE 't\\_%' ORDER BY 1",
    )
    .fetch_all(&mut admin)
    .await
    .unwrap();
    assert!(!schemas.is_empty(), "provisioning made data schemas with user tables");
    let tables: Vec<(String, String)> = sqlx::query_as(
        "SELECT schemaname::text, tablename::text FROM pg_policies WHERE policyname = 'tenant_isolation' \
         AND schemaname LIKE 't\\_%'",
    )
    .fetch_all(&mut admin)
    .await
    .unwrap();
    for (schema, table) in &tables {
        kn_db::testing::write_legacy_policy(&mut admin, schema, table)
            .await
            .unwrap();
    }
    let lines = std::sync::Mutex::new(Vec::new());
    let out = |line: &str| lines.lock().unwrap().push(line.to_owned());
    crate::migrate::org_tree::rewrite_isolation(&f.db, &out).await.unwrap();
    assert_eq!(lines.lock().unwrap().len(), tables.len());
    let stale: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM pg_policies WHERE policyname = 'tenant_isolation' AND schemaname LIKE 't\\_%' \
         AND NOT EXISTS (SELECT 1 FROM pg_policies c WHERE c.schemaname = 'public' AND c.tablename = 'org_node' \
              AND c.qual = pg_policies.qual AND c.with_check = pg_policies.with_check)",
    )
    .fetch_one(&mut admin)
    .await
    .unwrap();
    assert_eq!(stale, 0);
    crate::migrate::org_tree::rewrite_isolation(&f.db, &out).await.unwrap();
    assert_eq!(
        lines.lock().unwrap().len(),
        tables.len(),
        "a second run rewrites nothing"
    );
}
