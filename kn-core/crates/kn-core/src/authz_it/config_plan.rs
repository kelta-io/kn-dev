//! `POST /api/admin/config/plans` and `…/applies` through the real Core router and a real
//! PostgreSQL (spec p2/31 test map).
use std::collections::BTreeMap;

use super::apply_prereqs::pat;
use super::*;
use kn_db::ExportGuardMode;

fn plans(tenant: &T) -> String {
    format!("/{}/api/admin/config/plans", tenant.slug)
}

fn applies(tenant: &T) -> String {
    format!("/{}/api/admin/config/applies", tenant.slug)
}

fn document(kind: &str, attributes: Value) -> Value {
    json!({"data": {"type": kind, "attributes": attributes}})
}

/// A tree as the request's `files` attribute.
#[derive(Clone)]
pub(super) struct Tree(pub(super) Vec<Value>);

impl Tree {
    pub(super) fn edit(&mut self, path: &str, change: impl FnOnce(&mut Value)) {
        let file = self
            .0
            .iter_mut()
            .find(|f| f["path"] == path)
            .unwrap_or_else(|| panic!("no file {path}"));
        let mut content: Value = serde_json::from_str(file["content"].as_str().unwrap()).unwrap();
        change(&mut content);
        file["content"] = json!(serde_json::to_string_pretty(&content).unwrap() + "\n");
    }

    pub(super) fn add(&mut self, path: &str, mut content: Value) {
        if path.contains("collections") && !path.contains("fields") {
            crate::testing::add_id_prefix(&mut content);
        }
        self.0
            .push(json!({"path": path, "content": serde_json::to_string_pretty(&content).unwrap() + "\n"}));
    }

    pub(super) fn remove(&mut self, path: &str) {
        let before = self.0.len();
        self.0.retain(|f| f["path"] != path);
        assert_eq!(self.0.len() + 1, before, "no file {path}");
    }

    /// Without its manifest: the form a person edits.
    pub(super) fn authored(mut self) -> Self {
        self.remove("config-tree.json");
        self
    }

    fn paths(&self) -> Vec<&str> {
        self.0.iter().filter_map(|f| f["path"].as_str()).collect()
    }
}

impl Harness {
    /// The tenant's whole tree, as a client would receive it.
    pub(super) async fn tree(&self, tenant: &T) -> Tree {
        let path = format!("/{}/api/admin/config/exports", tenant.slug);
        let body = json!({"data": {"type": "config-exports", "attributes": {}}});
        let (status, exported) = self
            .call(Method::POST, &path, tenant, Some(tenant.admin), Some(body))
            .await;
        assert_eq!(status, StatusCode::OK, "{exported}");
        let files = exported["data"]["attributes"]["files"].as_array().unwrap();
        Tree(
            files
                .iter()
                .map(|f| json!({"path": f["path"], "content": f["content"]}))
                .collect(),
        )
    }

    pub(super) async fn plan(&self, tenant: &T, user: Uuid, tree: &Tree, extra: Value) -> (StatusCode, Value) {
        let mut attributes = json!({"files": tree.0, "mode": "full"});
        merge(&mut attributes, extra);
        self.call(
            Method::POST,
            &plans(tenant),
            tenant,
            Some(user),
            Some(document("config-plans", attributes)),
        )
        .await
    }

    pub(super) async fn apply(
        &self,
        tenant: &T,
        user: Uuid,
        tree: &Tree,
        plan: &Value,
        extra: Value,
    ) -> (StatusCode, Value) {
        let plan = &plan["data"]["attributes"];
        let mut attributes = json!({
            "files": tree.0,
            "mode": "full",
            "planDigest": plan["digest"],
            "touchesAdministrators": plan["touchesAdministrators"],
        });
        merge(&mut attributes, extra);
        self.call(
            Method::POST,
            &applies(tenant),
            tenant,
            Some(user),
            Some(document("config-applies", attributes)),
        )
        .await
    }
}

fn merge(into: &mut Value, extra: Value) {
    if let Value::Object(extra) = extra {
        for (key, value) in extra {
            into[key] = value;
        }
    }
}

/// R1, R21: a tree that matches the tenant plans no step and applies as no change.
#[sqlx::test(migrations = false)]
async fn an_exported_tree_plans_nothing(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let tree = h.tree(&h.a).await;
    let (status, plan) = h.plan(&h.a, h.a.admin, &tree, json!({})).await;
    assert_eq!(status, StatusCode::OK, "{plan}");
    assert_eq!(plan["data"]["attributes"]["steps"], json!([]), "{plan}");
    let (status, applied) = h.apply(&h.a, h.a.admin, &tree, &plan, json!({})).await;
    assert_eq!(status, StatusCode::OK, "{applied}");
    assert_eq!(applied["meta"]["outcome"], "no-changes");
}

/// Spec p2/08 Tree membership, p2/31 R7: a tenant whose seeded rows of the `readOnly` types read
/// `modified` (a recorded hash from an older seed, as on an upgraded tenant) still pulls a tree
/// that plans nothing. Before, the export carried those rows and the plan answered `422
/// ITEM_NOT_WRITABLE` (kn-dev config-staging).
#[sqlx::test(migrations = false)]
async fn stale_seed_hashes_of_read_only_types_leave_the_tree(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    // A full tree holds at least one item: the tenant's own, as staging's `tasks` sample.
    let mut own = h.tree(&h.a).await.authored();
    own.add_orders();
    h.applied(&h.a, &own, json!({})).await;
    let mut admin = h.tdb.admin().await;
    let stale = sqlx::query(
        "UPDATE package_resource SET content_hash = 'stale' WHERE tenant_id = $1 \
         AND resource_type IN ('activity-sources', 'components', 'event-types', 'permissions')",
    )
    .bind(h.a.uuid())
    .execute(&mut admin)
    .await
    .unwrap();
    assert!(stale.rows_affected() > 0, "the tenant has seeded read-only rows");
    drop(admin);
    let tree = h.tree(&h.a).await;
    let read_only = ["activity-sources/", "components/", "event-types/", "permissions/"];
    let named: Vec<&str> = tree
        .paths()
        .into_iter()
        .filter(|path| read_only.iter().any(|prefix| path.starts_with(prefix)))
        .collect();
    assert!(named.is_empty(), "{named:?}");
    h.plan_is_empty(&h.a, &tree).await;
    h.plan_is_empty(&h.a, &tree.authored()).await;
}

/// R1: without its manifest the same tree is an authored tree, and still plans nothing.
#[sqlx::test(migrations = false)]
async fn an_authored_copy_plans_nothing_then_one_edit_applies(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (status, created) = h
        .post(
            &h.a,
            h.a.admin,
            "profiles",
            json!({"name": "Plan Fixture", "description": "before"}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let mut tree = h.tree(&h.a).await.authored();
    let (status, plan) = h.plan(&h.a, h.a.admin, &tree, json!({})).await;
    assert_eq!(status, StatusCode::OK, "{plan}");
    assert_eq!(plan["data"]["attributes"]["steps"], json!([]), "{plan}");

    tree.edit(
        &core_config_tree::path::item("profiles", "Plan Fixture").unwrap(),
        |p| p["description"] = json!("after"),
    );
    let (status, plan) = h.plan(&h.a, h.a.admin, &tree, json!({})).await;
    assert_eq!(status, StatusCode::OK, "{plan}");
    let steps = plan["data"]["attributes"]["steps"].as_array().unwrap();
    assert_eq!(steps.len(), 1, "{plan}");
    assert_eq!(steps[0]["action"], "update", "{plan}");
    let (status, applied) = h.apply(&h.a, h.a.admin, &tree, &plan, json!({})).await;
    assert_eq!(status, StatusCode::CREATED, "{applied}");
    let (status, plan) = h.plan(&h.a, h.a.admin, &tree, json!({})).await;
    assert_eq!(status, StatusCode::OK, "{plan}");
    assert_eq!(plan["data"]["attributes"]["steps"], json!([]), "{plan}");
}

/// Kn-dev spec p3/04 B13: the scheduler writing a seeded job's `nextRunAt`, and a run its
/// `lastRunAt` and `lastStatus`, leaves the row unmodified: it stays out of the authored tree, and
/// a full plan of a tree authored before the writes has no step (before B13 it reset each row).
#[sqlx::test(migrations = false)]
async fn scheduler_writes_leave_seeded_jobs_unmodified(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let mut tree = h.tree(&h.a).await.authored();
    let seeded = |tree: &Tree| tree.paths().iter().any(|path| path.starts_with("scheduled-jobs/"));
    assert!(!seeded(&tree), "{:?}", tree.paths());
    tree.add_orders();
    h.applied(&h.a, &tree, json!({})).await;
    let mut admin = h.tdb.admin().await;
    let written = sqlx::query(
        "UPDATE scheduled_job SET next_run_at = now() + interval '1 day', last_run_at = now(), \
         last_status = 'SUCCEEDED' WHERE tenant_id = $1",
    )
    .bind(h.a.uuid())
    .execute(&mut admin)
    .await
    .unwrap();
    assert!(written.rows_affected() > 0, "the tenant has seeded jobs");
    h.plan_is_empty(&h.a, &tree).await;
    let after = h.tree(&h.a).await.authored();
    assert!(!seeded(&after), "{:?}", after.paths());
}

pub(super) fn item_path(kind: &str, key: &str) -> String {
    core_config_tree::path::item(kind, key).unwrap()
}

impl Tree {
    /// A collection and one string field.
    fn add_orders(&mut self) {
        self.add(
            &item_path("collections", "orders"),
            json!({"name": "orders", "displayName": "Orders"}),
        );
        self.add(
            &item_path("fields", "orders.title"),
            json!({"collectionId": "orders", "name": "title", "fieldType": "STRING"}),
        );
    }
}

impl Harness {
    async fn table_columns(&self, tenant: &T, table: &str) -> Vec<String> {
        let mut admin = self.tdb.admin().await;
        sqlx::query_scalar(
            "SELECT c.column_name::text FROM information_schema.columns c JOIN tenant t ON t.data_schema = c.table_schema \
             WHERE t.id = $1 AND c.table_name = $2 ORDER BY 1",
        )
        .bind(tenant.uuid())
        .bind(table)
        .fetch_all(&mut admin)
        .await
        .unwrap()
    }

    /// Plans and applies `tree`, which must succeed.
    async fn applied(&self, tenant: &T, tree: &Tree, extra: Value) -> Value {
        let (status, plan) = self.plan(tenant, tenant.admin, tree, json!({})).await;
        assert_eq!(status, StatusCode::OK, "{plan}");
        let (status, applied) = self.apply(tenant, tenant.admin, tree, &plan, extra).await;
        assert_eq!(status, StatusCode::CREATED, "{applied}");
        applied
    }

    async fn plan_is_empty(&self, tenant: &T, tree: &Tree) {
        let (status, plan) = self.plan(tenant, tenant.admin, tree, json!({})).await;
        assert_eq!(status, StatusCode::OK, "{plan}");
        assert_eq!(plan["data"]["attributes"]["steps"], json!([]), "{plan}");
    }

    async fn applies_log(&self, tenant: &T) -> Vec<Value> {
        let (status, log) = self.get(&applies(tenant), tenant, tenant.admin).await;
        assert_eq!(status, StatusCode::OK, "{log}");
        log["data"].as_array().unwrap().clone()
    }
}

/// R33, R38: a created collection and field make the table, and the tree then plans nothing.
#[sqlx::test(migrations = false)]
async fn a_created_collection_makes_its_table(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let mut tree = h.tree(&h.a).await.authored();
    tree.add_orders();
    let applied = h.applied(&h.a, &tree, json!({})).await;
    assert_eq!(applied["data"]["attributes"]["outcome"], "applied", "{applied}");
    assert!(h.table_columns(&h.a, "orders").await.contains(&"title".to_owned()));
    h.plan_is_empty(&h.a, &tree).await;
}

/// R18, R32: a dropped column needs `allowDestructive`, and then goes.
#[sqlx::test(migrations = false)]
async fn a_destructive_plan_needs_consent(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let mut tree = h.tree(&h.a).await.authored();
    tree.add_orders();
    h.applied(&h.a, &tree, json!({})).await;
    tree.remove(&item_path("fields", "orders.title"));
    let (status, plan) = h.plan(&h.a, h.a.admin, &tree, json!({})).await;
    assert_eq!(status, StatusCode::OK, "{plan}");
    assert_eq!(plan["data"]["attributes"]["destructive"], true, "{plan}");
    let (status, refused) = h.apply(&h.a, h.a.admin, &tree, &plan, json!({})).await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["errors"][0]["code"], "DESTRUCTIVE_NOT_ALLOWED");
    assert!(h.table_columns(&h.a, "orders").await.contains(&"title".to_owned()));
    let (status, applied) = h
        .apply(&h.a, h.a.admin, &tree, &plan, json!({"allowDestructive": true}))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{applied}");
    assert!(!h.table_columns(&h.a, "orders").await.contains(&"title".to_owned()));
    h.plan_is_empty(&h.a, &tree).await;
}

/// Race A1, R31, R39: a write between plan and apply is `PLAN_STALE`, nothing is written, and the
/// refusal is on the log.
#[sqlx::test(migrations = false)]
async fn a_write_after_the_plan_makes_it_stale(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let mut tree = h.tree(&h.a).await.authored();
    tree.add_orders();
    let (status, plan) = h.plan(&h.a, h.a.admin, &tree, json!({})).await;
    assert_eq!(status, StatusCode::OK, "{plan}");
    let (status, created) = h.post(&h.a, h.a.admin, "profiles", json!({"name": "Between"})).await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let (status, refused) = h.apply(&h.a, h.a.admin, &tree, &plan, json!({})).await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["errors"][0]["code"], "PLAN_STALE");
    assert!(
        refused["errors"][0]["meta"]["currentPlanDigest"].is_string(),
        "{refused}"
    );
    assert!(h.table_columns(&h.a, "orders").await.is_empty());
    let log = h.applies_log(&h.a).await;
    assert_eq!(log.len(), 1, "{log:?}");
    assert_eq!(log[0]["attributes"]["outcome"], "failed");
    assert_eq!(log[0]["attributes"]["errorCode"], "PLAN_STALE");
}

/// R39: an applied tree is on the log with its counts, and readable by id.
#[sqlx::test(migrations = false)]
async fn an_apply_is_recorded(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let mut tree = h.tree(&h.a).await.authored();
    tree.add_orders();
    let applied = h.applied(&h.a, &tree, json!({})).await;
    let id = applied["data"]["id"].as_str().unwrap();
    let (status, one) = h.get(&format!("{}/{id}", applies(&h.a)), &h.a, h.a.admin).await;
    assert_eq!(status, StatusCode::OK, "{one}");
    assert_eq!(one["data"]["attributes"]["counts"]["create"], 2, "{one}");
    assert_eq!(one["data"]["attributes"]["actorId"], json!(h.a.admin));
    assert_eq!(h.applies_log(&h.a).await.len(), 1);
    // Spec p2/40 rule 4: every resource has links.self, and the created one's is its Location.
    let link = format!("{}/{id}", applies(&h.a));
    assert_eq!(applied["data"]["links"]["self"], json!(link), "{applied}");
    assert_eq!(one["data"]["links"]["self"], json!(link), "{one}");
    assert_eq!(h.applies_log(&h.a).await[0]["links"]["self"], json!(link));
    let state = format!("/{}/api/admin/config/state", h.a.slug);
    let (status, current) = h.get(&state, &h.a, h.a.admin).await;
    assert_eq!(status, StatusCode::OK, "{current}");
    assert_eq!(current["data"]["links"]["self"], json!(state), "{current}");
    let (status, other) = h.get(&format!("{}/{id}", applies(&h.b)), &h.b, h.b.admin).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{other}");
}

/// R30: a pool of one is enough; the whole apply is one connection.
#[sqlx::test(migrations = false)]
async fn pool_one_no_second_checkout(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::with_pool_limit(pool, connect, Some(1)).await;
    let mut tree = h.tree(&h.a).await.authored();
    tree.add_orders();
    h.applied(&h.a, &tree, json!({})).await;
    h.plan_is_empty(&h.a, &tree).await;
}

/// R30: two applies of one tenant run one at a time: the second finds a changed base.
#[sqlx::test(migrations = false)]
async fn two_applies_serialize(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Arc::new(Harness::new(pool, connect).await);
    let mut tree = h.tree(&h.a).await.authored();
    tree.add_orders();
    let (status, plan) = h.plan(&h.a, h.a.admin, &tree, json!({})).await;
    assert_eq!(status, StatusCode::OK, "{plan}");
    let run = |h: Arc<Harness>, tree: Tree, plan: Value| {
        tokio::spawn(async move { h.apply(&h.a, h.a.admin, &tree, &plan, json!({})).await })
    };
    let first = run(h.clone(), tree.clone(), plan.clone());
    let second = run(h.clone(), tree.clone(), plan.clone());
    let (one, two) = (first.await.unwrap(), second.await.unwrap());
    // The loser finds either the winner's revision (503) or its base (409).
    let mut statuses = [one.0.as_u16(), two.0.as_u16()];
    statuses.sort_unstable();
    assert_eq!(statuses[0], 201, "{} {}", one.1, two.1);
    assert!(matches!(statuses[1], 409 | 503), "{} {}", one.1, two.1);
    h.plan_is_empty(&h.a, &tree).await;
}

/// R31: a true flag on a tree whose plan touches no administrator item is stale, and a false one
/// on a tree that does is too.
#[sqlx::test(migrations = false)]
async fn false_admin_flag_is_stale(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let mut tree = h.tree(&h.a).await.authored();
    tree.add_orders();
    let (status, plan) = h.plan(&h.a, h.a.admin, &tree, json!({})).await;
    assert_eq!(status, StatusCode::OK, "{plan}");
    assert_eq!(plan["data"]["attributes"]["touchesAdministrators"], false, "{plan}");
    let (status, refused) = h
        .apply(&h.a, h.a.admin, &tree, &plan, json!({"touchesAdministrators": true}))
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["errors"][0]["code"], "PLAN_STALE");
    let mut merge = Tree(Vec::new());
    merge.add_orders();
    let (status, refused) = h
        .apply(
            &h.a,
            h.a.admin,
            &merge,
            &plan,
            json!({"mode": "merge", "touchesAdministrators": true}),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["errors"][0]["code"], "PLAN_STALE");
}

impl Tree {
    /// [`Self::add_orders`], with a reference to the shared `public` users table.
    fn add_orders_with_owner(&mut self) {
        self.add_orders();
        self.add(
            &item_path("fields", "orders.owner"),
            json!({"collectionId": "orders", "name": "owner", "fieldType": "LOOKUP", "referenceCollectionId": "users"}),
        );
    }
}

/// A session of its own, in a transaction, for a lock the test holds.
struct Holder(sqlx::PgConnection);

impl Holder {
    async fn new(h: &Harness) -> Self {
        let mut connection = h.tdb.admin().await;
        sqlx::query("BEGIN").execute(&mut connection).await.unwrap();
        Self(connection)
    }

    async fn public_ddl(h: &Harness) -> Self {
        let mut holder = Self::new(h).await;
        sqlx::query("SELECT pg_advisory_xact_lock($1, $2)")
            .bind(kn_db::PUBLIC_DDL_LOCK_CLASS)
            .bind(kn_db::PUBLIC_DDL_LOCK_KEY)
            .execute(&mut holder.0)
            .await
            .unwrap();
        holder
    }

    async fn administrators(h: &Harness) -> Self {
        let mut holder = Self::new(h).await;
        sqlx::query("SELECT pg_advisory_xact_lock($1)")
            .bind(core_authz::grant::LOCK_KEY)
            .execute(&mut holder.0)
            .await
            .unwrap();
        holder
    }

    async fn release(mut self) {
        sqlx::query("ROLLBACK").execute(&mut self.0).await.unwrap();
    }
}

impl Harness {
    /// The session of this test's database that waits on an advisory lock, once one does.
    async fn advisory_waiter(&self) -> i32 {
        let mut admin = self.tdb.admin().await;
        for _ in 0..200 {
            // `pg_locks` is the whole server's: without the database, another test's waiter
            // answers, and the apply has not reached its lock yet.
            let pid: Option<i32> = sqlx::query_scalar(
                "SELECT pid FROM pg_locks WHERE locktype = 'advisory' AND NOT granted \
                 AND database = (SELECT oid FROM pg_database WHERE datname = current_database()) LIMIT 1",
            )
            .fetch_optional(&mut admin)
            .await
            .unwrap();
            if let Some(pid) = pid {
                return pid;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("nothing waits on an advisory lock");
    }

    /// A merge apply and how long it took, sent again while this replica's authorization converges
    /// after the last one (`503`, as a client would). A refusal applies nothing and is not timed.
    async fn apply_converged(&self, tree: &Tree, plan: &Value) -> (StatusCode, Value, Duration) {
        let mut answer = (StatusCode::SERVICE_UNAVAILABLE, Value::Null);
        let mut took = Duration::ZERO;
        for _ in 0..100 {
            let started = tokio::time::Instant::now();
            answer = self
                .apply(&self.a, self.a.admin, tree, plan, json!({"mode": "merge"}))
                .await;
            took = started.elapsed();
            if answer.0 != StatusCode::SERVICE_UNAVAILABLE || answer.1["errors"][0]["code"] != "DATABASE_BUSY" {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        (answer.0, answer.1, took)
    }

    /// A started apply of `tree`, stopped at its lock.
    async fn apply_at_the_lock(self: &Arc<Self>, tree: &Tree) -> tokio::task::JoinHandle<(StatusCode, Value)> {
        let (status, plan) = self.plan(&self.a, self.a.admin, tree, json!({})).await;
        assert_eq!(status, StatusCode::OK, "{plan}");
        let (h, tree) = (self.clone(), tree.clone());
        let apply = tokio::spawn(async move { h.apply(&h.a, h.a.admin, &tree, &plan, json!({})).await });
        self.advisory_waiter().await;
        apply
    }
}

/// R30: DDL on a shared table runs last under the platform lock, and a timeout there rolls the
/// whole apply back with `503 SCHEMA_BUSY`.
#[sqlx::test(migrations = false)]
async fn public_ddl_runs_last_and_times_out(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Arc::new(Harness::new(pool, connect).await);
    let mut tree = h.tree(&h.a).await.authored();
    tree.add_orders_with_owner();
    let holder = Holder::public_ddl(&h).await;
    let apply = h.apply_at_the_lock(&tree).await;
    let (status, refused) = apply.await.unwrap();
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{refused}");
    assert_eq!(refused["errors"][0]["code"], "SCHEMA_BUSY");
    assert!(h.table_columns(&h.a, "orders").await.is_empty(), "nothing stayed");
    holder.release().await;
    h.applied(&h.a, &tree, json!({})).await;
    assert!(h.table_columns(&h.a, "orders").await.contains(&"owner".to_owned()));
}

/// Race A2: a UI write behind an apply's guard runs after the commit, with no deadlock.
#[sqlx::test(migrations = false)]
async fn a_ui_write_waits_for_an_apply(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Arc::new(Harness::new(pool, connect).await);
    let mut tree = h.tree(&h.a).await.authored();
    tree.add_orders_with_owner();
    let holder = Holder::public_ddl(&h).await;
    let apply = h.apply_at_the_lock(&tree).await;
    let writer = h.clone();
    let write = tokio::spawn(async move {
        writer
            .post(&writer.a, writer.a.admin, "profiles", json!({"name": "Behind"}))
            .await
    });
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!write.is_finished(), "the write waits for the apply");
    holder.release().await;
    let (status, applied) = apply.await.unwrap();
    assert_eq!(status, StatusCode::CREATED, "{applied}");
    let (status, created) = write.await.unwrap();
    assert_eq!(status, StatusCode::CREATED, "{created}");
}

/// Race A3: an export or a plan begun during an apply waits, then sees all of it.
#[sqlx::test(migrations = false)]
async fn an_export_and_a_plan_wait_for_an_apply(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Arc::new(Harness::new(pool, connect).await);
    let mut tree = h.tree(&h.a).await.authored();
    tree.add_orders_with_owner();
    let holder = Holder::public_ddl(&h).await;
    let apply = h.apply_at_the_lock(&tree).await;
    let (exporter, planner, planned) = (h.clone(), h.clone(), tree.clone());
    let export = tokio::spawn(async move { exporter.tree(&exporter.a).await });
    let plan = tokio::spawn(async move { planner.plan(&planner.a, planner.a.admin, &planned, json!({})).await });
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!export.is_finished() && !plan.is_finished(), "both wait for the apply");
    holder.release().await;
    let (status, applied) = apply.await.unwrap();
    assert_eq!(status, StatusCode::CREATED, "{applied}");
    let exported = export.await.unwrap();
    assert!(exported.paths().contains(&item_path("collections", "orders").as_str()));
    let (status, plan) = plan.await.unwrap();
    assert_eq!(status, StatusCode::OK, "{plan}");
    assert_eq!(plan["data"]["attributes"]["steps"], json!([]), "{plan}");
}

/// Race A5, R36: a request gone before commit leaves no row, no DDL and no event, and the next
/// plan equals the first.
#[sqlx::test(migrations = false)]
async fn crash_before_commit_leaves_nothing(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Arc::new(Harness::new(pool, connect).await);
    let mut tree = h.tree(&h.a).await.authored();
    tree.add_orders_with_owner();
    let (_, first) = h.plan(&h.a, h.a.admin, &tree, json!({})).await;
    let holder = Holder::public_ddl(&h).await;
    let marks = h.outbox_rows().await;
    let apply = h.apply_at_the_lock(&tree).await;
    apply.abort();
    let _ = apply.await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    holder.release().await;
    let (_, second) = h.plan(&h.a, h.a.admin, &tree, json!({})).await;
    assert_eq!(
        first["data"]["attributes"]["digest"],
        second["data"]["attributes"]["digest"]
    );
    assert!(h.table_columns(&h.a, "orders").await.is_empty());
    assert_eq!(h.events_after(marks).await, 0, "no event");
}

/// Race A6: a connection lost at the end is an error to the client, and the tree still plans as
/// it did: nothing committed.
#[sqlx::test(migrations = false)]
async fn a_lost_connection_is_an_error_and_changes_nothing(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Arc::new(Harness::new(pool, connect).await);
    let mut tree = h.tree(&h.a).await.authored();
    tree.add_orders_with_owner();
    let (_, first) = h.plan(&h.a, h.a.admin, &tree, json!({})).await;
    let holder = Holder::public_ddl(&h).await;
    let apply = h.apply_at_the_lock(&tree).await;
    let pid = h.advisory_waiter().await;
    let mut admin = h.tdb.admin().await;
    sqlx::query("SELECT pg_terminate_backend($1)")
        .bind(pid)
        .execute(&mut admin)
        .await
        .unwrap();
    let (status, body) = apply.await.unwrap();
    assert!(status.is_server_error(), "{status} {body}");
    holder.release().await;
    let (_, second) = h.plan(&h.a, h.a.admin, &tree, json!({})).await;
    assert_eq!(
        first["data"]["attributes"]["digest"],
        second["data"]["attributes"]["digest"]
    );
}

/// R30: two tenants' DDL on one shared table queue on the platform lock and never deadlock.
#[sqlx::test(migrations = false)]
async fn two_tenants_public_ddl_no_deadlock(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Arc::new(Harness::new(pool, connect).await);
    let run = |h: Arc<Harness>, first: bool| {
        tokio::spawn(async move {
            let tenant = if first { &h.a } else { &h.b };
            let mut tree = h.tree_of(tenant).await;
            tree.add_orders_with_owner();
            h.applied(tenant, &tree, json!({})).await;
        })
    };
    let (one, two) = (run(h.clone(), true), run(h.clone(), false));
    one.await.unwrap();
    two.await.unwrap();
    assert!(h.table_columns(&h.a, "orders").await.contains(&"owner".to_owned()));
    assert!(h.table_columns(&h.b, "orders").await.contains(&"owner".to_owned()));
}

fn grant_change(tree: &mut Tree) {
    tree.add(
        &item_path("profiles", "Granted"),
        json!({"name": "Granted", "description": "a profile"}),
    );
}

/// R30: the administrator lock is taken only by a flagged apply, and its wait ends at the lock
/// budget, not the deadline.
#[sqlx::test(migrations = false)]
async fn admin_lock_only_when_flagged(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let holder = Holder::administrators(&h).await;
    let mut tree = h.tree(&h.a).await.authored();
    tree.add_orders();
    h.applied(&h.a, &tree, json!({})).await;

    grant_change(&mut tree);
    let (status, plan) = h.plan(&h.a, h.a.admin, &tree, json!({})).await;
    assert_eq!(status, StatusCode::OK, "{plan}");
    assert_eq!(plan["data"]["attributes"]["touchesAdministrators"], true, "{plan}");
    let started = tokio::time::Instant::now();
    let (status, refused) = h.apply(&h.a, h.a.admin, &tree, &plan, json!({})).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{refused}");
    assert_eq!(refused["errors"][0]["code"], "SCHEMA_BUSY");
    assert!(started.elapsed() < Duration::from_secs(25), "the budget ends the wait");
    holder.release().await;
    h.applied(&h.a, &tree, json!({})).await;
}

/// R41: a wait for the tenant guard ends at the lock budget, far inside the apply's deadline.
#[sqlx::test(migrations = false)]
async fn lock_budget_is_apart_from_deadline(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let mut tree = h.tree(&h.a).await.authored();
    tree.add_orders();
    let (status, plan) = h.plan(&h.a, h.a.admin, &tree, json!({})).await;
    assert_eq!(status, StatusCode::OK, "{plan}");
    let scope = h.scope(&h.a).await;
    let mut writer =
        h.db.begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    writer.export_write_guard(ExportGuardMode::RowExclusive).await.unwrap();
    let started = tokio::time::Instant::now();
    let (status, refused) = h.apply(&h.a, h.a.admin, &tree, &plan, json!({})).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{refused}");
    assert_eq!(refused["errors"][0]["code"], "SCHEMA_BUSY", "{refused}");
    assert!(started.elapsed() < Duration::from_secs(25), "the budget ends the wait");
    writer.rollback().await.unwrap();
    h.applied(&h.a, &tree, json!({})).await;
}

/// R30: a caller demoted while the apply waits is judged under the locks.
#[sqlx::test(migrations = false)]
async fn demoted_during_the_wait_is_refused(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Arc::new(Harness::new(pool, connect).await);
    let mut tree = h.tree(&h.a).await.authored();
    tree.add_orders();
    let (status, plan) = h.plan(&h.a, h.a.admin, &tree, json!({})).await;
    assert_eq!(status, StatusCode::OK, "{plan}");
    let scope = h.scope(&h.a).await;
    let mut writer =
        h.db.begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    writer.export_write_guard(ExportGuardMode::RowExclusive).await.unwrap();
    writer.security_metadata_exclusive(h.a.id).await.unwrap();
    let lesser = h.profile(&h.a, "Standard User").await;
    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(core_authz::grant::LOCK_KEY)
        .execute(writer.conn())
        .await
        .unwrap();
    sqlx::query("SELECT kn_test.root_profile((SELECT tenant_id FROM platform_user WHERE id = $2), $2, $1)")
        .bind(lesser)
        .bind(h.a.admin)
        .execute(writer.conn())
        .await
        .unwrap();
    let (applier, applied) = (h.clone(), tree.clone());
    let apply = tokio::spawn(async move {
        applier
            .apply(&applier.a, applier.a.admin, &applied, &plan, json!({}))
            .await
    });
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!apply.is_finished(), "the apply waits for the guard");
    writer.commit().await.unwrap();
    let (status, refused) = apply.await.unwrap();
    assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");
    assert!(h.table_columns(&h.a, "orders").await.is_empty());
}

/// R30: a busy table bounds the DDL session; the apply ends with `503`, not a hung transaction.
#[sqlx::test(migrations = false)]
async fn ddl_session_stays_bounded(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let mut tree = h.tree(&h.a).await.authored();
    tree.add_orders();
    h.applied(&h.a, &tree, json!({})).await;
    let mut holder = Holder::new(&h).await;
    let schema: String = sqlx::query_scalar("SELECT data_schema FROM tenant WHERE id = $1")
        .bind(h.a.uuid())
        .fetch_one(&mut holder.0)
        .await
        .unwrap();
    sqlx::QueryBuilder::<sqlx::Postgres>::new(format!("LOCK TABLE \"{schema}\".orders IN ACCESS SHARE MODE"))
        .build()
        .execute(&mut holder.0)
        .await
        .unwrap();
    tree.add(
        &item_path("fields", "orders.extra"),
        json!({"collectionId": "orders", "name": "extra", "fieldType": "STRING"}),
    );
    let (status, plan) = h.plan(&h.a, h.a.admin, &tree, json!({})).await;
    assert_eq!(status, StatusCode::OK, "{plan}");
    let (status, refused) = h.apply(&h.a, h.a.admin, &tree, &plan, json!({})).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{refused}");
    holder.release().await;
}

/// R34: every row an apply wrote, a cascade's children too, names the apply in its history.
#[sqlx::test(migrations = false)]
async fn cascade_history_names_the_apply(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (status, kept) = h.post(&h.a, h.a.admin, "profiles", json!({"name": "Kept"})).await;
    assert_eq!(status, StatusCode::CREATED, "{kept}");
    let mut tree = h.tree(&h.a).await.authored();
    let before = tree.clone();
    tree.add_orders();
    let created = h.applied(&h.a, &tree, json!({})).await;
    let id = crate::testing::parse_any(created["data"]["id"].as_str().unwrap()).unwrap();
    assert_eq!(
        h.versions_of(id).await,
        6,
        "the collection, its field and its audit fields"
    );
    let removed = h.applied(&h.a, &before, json!({"allowDestructive": true})).await;
    let id = crate::testing::parse_any(removed["data"]["id"].as_str().unwrap()).unwrap();
    assert_eq!(
        h.versions_of(id).await,
        6,
        "the removed collection and its cascaded fields"
    );
}

/// R30: the apply needs no session state between statements, so transaction pooling carries it.
#[sqlx::test(migrations = false)]
async fn pgbouncer_transaction_mode(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::through_pgbouncer(pool, connect).await;
    let mut tree = h.tree(&h.a).await.authored();
    tree.add_orders_with_owner();
    h.applied(&h.a, &tree, json!({})).await;
    h.plan_is_empty(&h.a, &tree).await;
    h.tdb.disconnect_others().await;
}

impl Harness {
    async fn tree_of(&self, tenant: &T) -> Tree {
        self.tree(tenant).await.authored()
    }

    /// The outbox's position. A rollback moves the sequence and leaves no row.
    async fn outbox_rows(&self) -> i64 {
        let mut admin = self.tdb.admin().await;
        sqlx::query_scalar("SELECT coalesce(pg_sequence_last_value(pg_get_serial_sequence('outbox', 'seq')), 0)")
            .fetch_one(&mut admin)
            .await
            .unwrap()
    }

    async fn events_after(&self, mark: i64) -> i64 {
        let mut admin = self.tdb.admin().await;
        sqlx::query_scalar("SELECT count(*) FROM outbox WHERE seq > $1")
            .bind(mark)
            .fetch_one(&mut admin)
            .await
            .unwrap()
    }

    async fn versions_of(&self, apply: Uuid) -> i64 {
        let mut admin = self.tdb.admin().await;
        sqlx::query_scalar("SELECT count(*) FROM record_version WHERE apply_id = $1")
            .bind(apply)
            .fetch_one(&mut admin)
            .await
            .unwrap()
    }
}

impl Harness {
    /// Runs the convergence pass in a transaction of its own, over `expected`.
    async fn converge(
        &self,
        tenant: &T,
        expected: core_config::plan::Expected,
    ) -> Result<(), core_config::run::RunError> {
        let scope = self.scope(tenant).await;
        let mut tx = self
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
        let types = core_metadata::config::ConfigTypes::new(self.registry.clone());
        let mut store = core_metadata::store::Tx::Tenant(&mut tx);
        let catalog = core_metadata::fields::tenant_catalog(&self.registry, &mut store)
            .await
            .unwrap();
        core_config::run::converge(
            &mut store,
            &types,
            &self.pipeline,
            &core_metadata::config::NoPlatformRows,
            &catalog,
            &expected,
        )
        .await
    }
}

fn node(kind: &str, key: &str) -> core_metadata::graph::NodeId {
    core_metadata::graph::NodeId::new(kind, key)
}

fn form(value: Value) -> Option<serde_json::Map<String, Value>> {
    value.as_object().cloned()
}

/// R37: what a hook rewrote after the plan differs from the desired form, and stops the apply.
#[sqlx::test(migrations = false)]
async fn a_rewriting_hook_is_not_converged(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let (status, created) = h
        .post(
            &h.a,
            h.a.admin,
            "profiles",
            json!({"name": "Rewritten", "description": "stored"}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let matching = form(json!({"name": "Rewritten", "description": "stored"}));
    let wanted = form(json!({"name": "Rewritten", "description": "wanted"}));
    let key = node("profiles", "Rewritten");
    h.converge(&h.a, BTreeMap::from([(key.clone(), matching)]))
        .await
        .unwrap();
    let error = h
        .converge(&h.a, BTreeMap::from([(key.clone(), wanted)]))
        .await
        .unwrap_err();
    assert!(matches!(error, core_config::run::RunError::NotConverged(n) if n == key));
}

/// R37: a cascade that took something the tree still holds cannot pass, and neither can a row a
/// delete left.
#[sqlx::test(migrations = false)]
async fn a_lost_cascade_child_is_not_converged(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let lost = node("profiles", "Lost");
    let error = h
        .converge(&h.a, BTreeMap::from([(lost.clone(), form(json!({"name": "Lost"})))]))
        .await
        .unwrap_err();
    assert!(matches!(error, core_config::run::RunError::NotConverged(n) if n == lost));
    let (status, created) = h.post(&h.a, h.a.admin, "profiles", json!({"name": "Left"})).await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let left = node("profiles", "Left");
    let error = h
        .converge(&h.a, BTreeMap::from([(left.clone(), None)]))
        .await
        .unwrap_err();
    assert!(matches!(error, core_config::run::RunError::NotConverged(n) if n == left));
}

/// R37: an unedited package row a tree names is a plain keep: compared, and equal.
#[sqlx::test(migrations = false)]
async fn unedited_package_keep_converges(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let id = h.profile(&h.a, "Read Only").await;
    let (status, row) = h.get(&api_path(&h.a, &format!("profiles/{id}")), &h.a, h.a.admin).await;
    assert_eq!(status, StatusCode::OK, "{row}");
    let mut tree = h.tree(&h.a).await.authored();
    tree.add(
        &item_path("profiles", "Read Only"),
        json!({"name": "Read Only", "description": row["data"]["attributes"]["description"]}),
    );
    tree.add_orders();
    h.applied(&h.a, &tree, json!({})).await;
    h.plan_is_empty(&h.a, &tree).await;
}

/// R23, R33: a package row the tenant edited, gone from a full tree, returns to its packaged
/// content, even when an older version wrote it, and the tree then plans nothing.
#[sqlx::test(migrations = false)]
async fn reset_after_package_upgrade_converges(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let id = h.profile(&h.a, "Read Only").await;
    let (_, packaged) = h.get(&api_path(&h.a, &format!("profiles/{id}")), &h.a, h.a.admin).await;
    h.execute(
        "UPDATE profile SET description = 'an older version', is_system = false WHERE tenant_id = $1 AND id = $2",
        h.a.uuid(),
        id,
    )
    .await;
    h.execute(
        "UPDATE package_resource SET package_version = '0.0.1' WHERE tenant_id = $1 AND resource_id = $2",
        h.a.uuid(),
        id,
    )
    .await;
    let mut tree = h.tree(&h.a).await.authored();
    tree.remove(&item_path("profiles", "Read Only"));
    tree.add_orders();
    let (status, plan) = h.plan(&h.a, h.a.admin, &tree, json!({})).await;
    assert_eq!(status, StatusCode::OK, "{plan}");
    let steps = plan["data"]["attributes"]["steps"].as_array().unwrap();
    assert!(steps.iter().any(|s| s["action"] == "reset"), "{plan}");
    let (status, applied) = h
        .apply(&h.a, h.a.admin, &tree, &plan, json!({"allowDestructive": true}))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{applied}");
    let (_, row) = h.get(&api_path(&h.a, &format!("profiles/{id}")), &h.a, h.a.admin).await;
    assert_eq!(
        row["data"]["attributes"]["description"],
        packaged["data"]["attributes"]["description"]
    );
    h.plan_is_empty(&h.a, &tree).await;
}

/// R42: a create over a package row the tenant deleted drops that provenance: the row is the
/// tenant's.
#[sqlx::test(migrations = false)]
async fn create_over_keep_deleted(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let id = h.profile(&h.a, "Marketing User").await;
    h.execute(
        "DELETE FROM profile_system_permission WHERE tenant_id = $1 AND profile_id = $2",
        h.a.uuid(),
        id,
    )
    .await;
    h.execute("DELETE FROM profile WHERE tenant_id = $1 AND id = $2", h.a.uuid(), id)
        .await;
    let provenance = "SELECT count(*) FROM package_resource WHERE tenant_id = $1 AND natural_key = 'Marketing User'";
    assert_eq!(h.count(provenance, &h.a).await, 1);
    let mut tree = h.tree(&h.a).await.authored();
    tree.add(
        &item_path("profiles", "Marketing User"),
        json!({"name": "Marketing User", "description": "the tenant's"}),
    );
    h.applied(&h.a, &tree, json!({})).await;
    assert_eq!(h.count(provenance, &h.a).await, 0);
    h.plan_is_empty(&h.a, &tree).await;
}

/// R35: a step reaches a row only through the pipeline.
#[test]
fn no_store_call_outside_pipeline() {
    let run = include_str!("../../../core-config/src/run.rs");
    for call in [
        "store::create",
        "store::update",
        "store::delete",
        "store::insert",
        "sqlx::",
    ] {
        assert!(!run.contains(call), "run.rs calls {call}");
    }
}

/// R30: when an apply waits on its last lock it already holds the universal order's others.
#[sqlx::test(migrations = false)]
async fn lock_order_matches_universal_order(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Arc::new(Harness::new(pool, connect).await);
    let mut tree = h.tree(&h.a).await.authored();
    grant_change(&mut tree);
    let holder = Holder::administrators(&h).await;
    let apply = h.apply_at_the_lock(&tree).await;
    let pid = h.advisory_waiter().await;
    let mut admin = h.tdb.admin().await;
    let relations: Vec<(String, String)> = sqlx::query_as(
        "SELECT c.relname::text, l.mode FROM pg_locks l JOIN pg_class c ON c.oid = l.relation \
         WHERE l.pid = $1 AND l.granted AND c.relname IN ('kn_export_catalog_guard', '_kn_export_snapshot_guard') \
         ORDER BY 1",
    )
    .bind(pid)
    .fetch_all(&mut admin)
    .await
    .unwrap();
    assert_eq!(
        relations,
        [
            ("_kn_export_snapshot_guard".to_owned(), "AccessExclusiveLock".to_owned()),
            ("kn_export_catalog_guard".to_owned(), "ShareLock".to_owned()),
        ]
    );
    let fences: Vec<(i64, String)> = sqlx::query_as(
        "SELECT l.classid::bigint, l.mode FROM pg_locks l WHERE l.pid = $1 AND l.locktype = 'advisory' AND l.granted \
         ORDER BY 1",
    )
    .bind(pid)
    .fetch_all(&mut admin)
    .await
    .unwrap();
    let held = |class: i32, mode: &str| fences.iter().any(|(c, m)| *c == i64::from(class) && m == mode);
    assert!(held(kn_db::UI_INPUT_LOCK_CLASS, "ShareLock"), "{fences:?}");
    assert!(held(kn_db::SECURITY_METADATA_LOCK_CLASS, "ExclusiveLock"), "{fences:?}");
    holder.release().await;
    let (status, applied) = apply.await.unwrap();
    assert_eq!(status, StatusCode::CREATED, "{applied}");
}

/// Race A4: a catalog writer waits for an apply, and while it waits later `SHARE` requests of any
/// tenant queue behind it; all of them finish once the apply commits.
#[sqlx::test(migrations = false)]
async fn a_definition_change_waits_for_an_apply(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Arc::new(Harness::new(pool, connect).await);
    let mut tree = h.tree(&h.a).await.authored();
    tree.add_orders_with_owner();
    let other = h.tree(&h.b).await;
    let holder = Holder::public_ddl(&h).await;
    let apply = h.apply_at_the_lock(&tree).await;
    let definer = h.clone();
    let definition = tokio::spawn(async move {
        let mut holder = Holder::new(&definer).await;
        sqlx::query("LOCK TABLE public.kn_export_catalog_guard IN ROW EXCLUSIVE MODE")
            .execute(&mut holder.0)
            .await
            .unwrap();
        holder.release().await;
    });
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(
        !definition.is_finished(),
        "the definition change waits on the catalog guard"
    );
    let planner = h.clone();
    let queued = tokio::spawn(async move { planner.plan(&planner.b, planner.b.admin, &other, json!({})).await });
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!queued.is_finished(), "another tenant's plan queues behind the writer");
    holder.release().await;
    let (status, applied) = apply.await.unwrap();
    assert_eq!(status, StatusCode::CREATED, "{applied}");
    definition.await.unwrap();
    let (status, plan) = queued.await.unwrap();
    assert_eq!(status, StatusCode::OK, "{plan}");
}

/// Race A7: the largest plan the bound allows applies inside the deadline, in time linear in its
/// steps. The type is outside the administrator footprint: such a plan has the shorter deadline.
#[sqlx::test(migrations = false)]
#[ignore = "minutes of work: the nightly suite runs it"]
async fn the_largest_apply_is_linear(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let batch = |tree: &mut Tree, prefix: &str, count: usize| {
        for i in 0..count {
            let name = format!("{prefix}{i}");
            let item = json!({"name": name, "displayName": name, "items": []});
            tree.add(&item_path("ui-menus", &name), item);
        }
    };
    let mut small = Tree(Vec::new());
    batch(&mut small, "small", 1_000);
    let (status, plan) = h.plan(&h.a, h.a.admin, &small, json!({"mode": "merge"})).await;
    assert_eq!(status, StatusCode::OK, "{plan}");
    let (status, applied, thousand) = h.apply_converged(&small, &plan).await;
    assert_eq!(status, StatusCode::CREATED, "{applied}");

    let mut large = Tree(Vec::new());
    batch(&mut large, "large", 10_000);
    let (status, plan) = h.plan(&h.a, h.a.admin, &large, json!({"mode": "merge"})).await;
    assert_eq!(status, StatusCode::OK, "{plan}");
    let (status, applied, ten_thousand) = h.apply_converged(&large, &plan).await;
    assert_eq!(status, StatusCode::CREATED, "{applied}");
    assert!(ten_thousand < Duration::from_secs(120), "{ten_thousand:?}");
    assert!(
        ten_thousand < thousand * 15,
        "1000: {thousand:?}, 10000: {ten_thousand:?}"
    );
}

/// What applying the whole tree takes: admission, and the grant types' read.
pub(super) const SETUP: [&str; 4] = ["API_ACCESS", "VIEW_SETUP", "CUSTOMIZE_APPLICATION", "MANAGE_USERS"];

/// The permission a test's setting definition asks for, which [`SETUP`] does not hold.
const RARE: &str = "MANAGE_CONNECTED_APPS";

impl Tree {
    /// The file of the grant of `permission` on `profile`, by its content.
    fn grant_path(&self, profile: &str, permission: &str) -> String {
        let file = self.0.iter().find(|f| {
            let path = f["path"].as_str().unwrap();
            let content: Value = serde_json::from_str(f["content"].as_str().unwrap()).unwrap_or(Value::Null);
            path.starts_with("profile-system-permissions/")
                && content["profileId"] == profile
                && content["permissionName"] == permission
        });
        file.unwrap_or_else(|| panic!("no grant {permission} on {profile}"))["path"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    /// A tenant-scope value of `key`.
    pub(super) fn add_setting(&mut self, key: &str, value: Value) {
        self.add(
            &item_path("setting-values", &format!("tenant:{key}")),
            json!({"scope": "tenant", "key": key, "value": value}),
        );
    }
}

impl Harness {
    /// A profile holding `permissions`, and a user on it.
    pub(super) async fn on_profile(&self, tenant: &T, name: &str, permissions: &[&str]) -> Uuid {
        let (status, body) = self
            .post(
                tenant,
                tenant.admin,
                "profiles",
                json!({"name": name, "description": "a profile"}),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let profile = body["data"]["id"].as_str().unwrap().to_owned();
        for permission in permissions {
            let grant = json!({"profileId": profile, "permissionName": permission});
            let (status, body) = self
                .post(tenant, tenant.admin, "profile-system-permissions", grant)
                .await;
            assert_eq!(status, StatusCode::CREATED, "{body}");
        }
        let email = format!("{}@tenant.example.com", name.to_lowercase().replace(' ', "-"));
        self.user(tenant, &email, name).await
    }

    async fn move_to_profile(&self, tenant: &T, user: Uuid, name: &str) {
        let profile = self.profile(tenant, name).await;
        self.execute(
            "SELECT kn_test.root_profile((SELECT tenant_id FROM platform_user WHERE id = $2), $2, $1)",
            profile,
            user,
        )
        .await;
    }

    /// The value of `query.page-size.default` now needs [`RARE`].
    async fn rare_setting(&self) {
        let mut admin = self.tdb.admin().await;
        sqlx::query("UPDATE setting_definition SET write_permission = $1 WHERE key = 'query.page-size.default'")
            .bind(RARE)
            .execute(&mut admin)
            .await
            .unwrap();
    }

    async fn apply_on_pat(&self, tenant: &T, user: Uuid, tree: &Tree, plan: &Value) -> (StatusCode, Value) {
        self.apply_on(super::apply_prereqs::PAT, tenant, user, tree, plan).await
    }

    /// The apply of `plan` with an assertion whose `amr` is `amr`.
    async fn apply_on(&self, amr: &str, tenant: &T, user: Uuid, tree: &Tree, plan: &Value) -> (StatusCode, Value) {
        let plan = &plan["data"]["attributes"];
        let body = document(
            "config-applies",
            json!({
                "files": tree.0,
                "mode": "full",
                "planDigest": plan["digest"],
                "touchesAdministrators": plan["touchesAdministrators"],
                "allowDestructive": true,
            }),
        );
        super::apply_prereqs::with_amr(self, amr, Method::POST, &applies(tenant), tenant, user, Some(body)).await
    }

    async fn approve(&self, tenant: &T, user: Uuid, tree: &Tree, plan: &Value) -> (StatusCode, Value) {
        let body = approval_body(tree, plan);
        self.call(Method::POST, &approvals(tenant), tenant, Some(user), Some(body))
            .await
    }

    /// `orders` applied, then a tree that removes its `title`, and the plan of that tree.
    async fn destructive_plan(&self, tenant: &T) -> (Tree, Value) {
        let mut tree = self.tree(tenant).await.authored();
        tree.add_orders();
        self.applied(tenant, &tree, json!({})).await;
        tree.remove(&item_path("fields", "orders.title"));
        let (status, plan) = self.plan(tenant, tenant.admin, &tree, json!({})).await;
        assert_eq!(status, StatusCode::OK, "{plan}");
        assert_eq!(plan["data"]["attributes"]["destructive"], true, "{plan}");
        (tree, plan)
    }

    async fn approvals_left(&self, tenant: &T) -> i64 {
        let mut admin = self.tdb.admin().await;
        sqlx::query_scalar("SELECT count(*) FROM config_plan_approval WHERE tenant_id = $1 AND consumed_at IS NULL")
            .bind(tenant.uuid())
            .fetch_one(&mut admin)
            .await
            .unwrap()
    }
}

fn approvals(tenant: &T) -> String {
    format!("/{}/api/admin/config/approvals", tenant.slug)
}

fn approval_body(tree: &Tree, plan: &Value) -> Value {
    let plan = &plan["data"]["attributes"];
    document(
        "config-approvals",
        json!({
            "files": tree.0,
            "mode": "full",
            "planDigest": plan["digest"],
            "touchesAdministrators": plan["touchesAdministrators"],
        }),
    )
}

pub(super) fn step_of(plan: &Value, kind: &str, action: &str) -> Option<usize> {
    let steps = plan["data"]["attributes"]["steps"].as_array().unwrap();
    steps.iter().position(|s| s["type"] == kind && s["action"] == action)
}

/// R22, C10: the last administrator is judged on the whole apply, with its other steps.
#[sqlx::test(migrations = false)]
async fn last_admin_refused_in_a_mixed_apply(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    h.on_profile(&h.a, "Keepers", &SETUP).await;
    h.move_to_profile(&h.a, h.a.admin, "Keepers").await;
    let mut tree = h.tree(&h.a).await.authored();
    tree.add_orders();
    tree.remove(&tree.grant_path("Keepers", "API_ACCESS"));
    let (status, plan) = h.plan(&h.a, h.a.admin, &tree, json!({})).await;
    assert_eq!(status, StatusCode::OK, "{plan}");
    assert_eq!(plan["data"]["attributes"]["selfLockout"], true, "{plan}");
    assert_eq!(plan["data"]["attributes"]["touchesAdministrators"], true, "{plan}");
    let (status, refused) = h
        .apply(&h.a, h.a.admin, &tree, &plan, json!({"allowDestructive": true}))
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["errors"][0]["code"], LAST_PLATFORM_ADMIN, "{refused}");
    assert!(h.table_columns(&h.a, "orders").await.is_empty());
}

/// R22, R37: a consented lockout commits, though the caller loses what admitted them, and the
/// convergence pass still reads on the authority pinned at admission.
#[sqlx::test(migrations = false)]
async fn consented_self_lockout_commits(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let deployer = h.on_profile(&h.b, "Deployers", &SETUP).await;
    let mut tree = h.tree(&h.b).await.authored();
    tree.remove(&tree.grant_path("Deployers", "CUSTOMIZE_APPLICATION"));
    let (status, plan) = h.plan(&h.b, deployer, &tree, json!({})).await;
    assert_eq!(status, StatusCode::OK, "{plan}");
    assert_eq!(plan["data"]["attributes"]["selfLockout"], true, "{plan}");
    let (status, refused) = h.apply(&h.b, deployer, &tree, &plan, json!({})).await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["errors"][0]["code"], "DESTRUCTIVE_NOT_ALLOWED");
    let (status, applied) = h
        .apply(&h.b, deployer, &tree, &plan, json!({"allowDestructive": true}))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{applied}");
    assert_eq!(applied["data"]["attributes"]["selfLockout"], true, "{applied}");
    h.plan_is_empty(&h.b, &tree).await;
    let (status, refused) = h.apply(&h.b, deployer, &tree, &plan, json!({})).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "the lockout is real: {refused}");
}

/// R37: steps after the removal of the caller's permission run on the pinned principal.
#[sqlx::test(migrations = false)]
async fn steps_after_a_removed_permission_still_run(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let deployer = h.on_profile(&h.b, "Deployers", &SETUP).await;
    h.on_profile(&h.b, "Spare", &["API_ACCESS"]).await;
    let mut tree = h.tree(&h.b).await.authored();
    tree.remove(&tree.grant_path("Deployers", "CUSTOMIZE_APPLICATION"));
    tree.remove(&tree.grant_path("Deployers", "VIEW_SETUP"));
    tree.remove(&tree.grant_path("Spare", "API_ACCESS"));
    let (status, plan) = h.plan(&h.b, deployer, &tree, json!({})).await;
    assert_eq!(status, StatusCode::OK, "{plan}");
    let deletes = plan["data"]["attributes"]["steps"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|s| s["action"] == "delete")
        .count();
    assert_eq!(deletes, 3, "{plan}");
    let (status, applied) = h
        .apply(&h.b, deployer, &tree, &plan, json!({"allowDestructive": true}))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{applied}");
    h.plan_is_empty(&h.b, &tree).await;
}

/// R49: a delete after the removal of the grant that allows it still passes: every write is
/// judged on the authority pinned at admission.
#[sqlx::test(migrations = false)]
async fn a_delete_after_a_removed_grant_keeps_pinned_authority(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let deployer = h.on_profile(&h.b, "Deployers", &SETUP).await;
    let mut tree = h.tree(&h.b).await.authored();
    tree.add_orders();
    h.applied(&h.b, &tree, json!({})).await;
    tree.remove(&tree.grant_path("Deployers", "CUSTOMIZE_APPLICATION"));
    tree.remove(&item_path("fields", "orders.title"));
    let (status, plan) = h.plan(&h.b, deployer, &tree, json!({})).await;
    assert_eq!(status, StatusCode::OK, "{plan}");
    let grant = step_of(&plan, "profile-system-permissions", "delete").expect("the grant's step");
    let field = step_of(&plan, "fields", "delete").expect("the field's step");
    assert!(grant < field, "the field goes after the grant: {plan}");
    let (status, applied) = h
        .apply(&h.b, deployer, &tree, &plan, json!({"allowDestructive": true}))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{applied}");
    h.plan_is_empty(&h.b, &tree).await;
}

/// R24, R49: who may write a setting is outside the digest: one tree has one digest for an
/// admin and for a caller who sees it `unwritable` and is refused at apply.
#[sqlx::test(migrations = false)]
async fn unwritable_is_outside_the_digest(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let deployer = h.on_profile(&h.b, "Deployers", &SETUP).await;
    h.rare_setting().await;
    let mut tree = h.tree(&h.b).await.authored();
    tree.add_setting("query.page-size.default", json!(5));
    let (status, theirs) = h.plan(&h.b, h.b.admin, &tree, json!({})).await;
    assert_eq!(status, StatusCode::OK, "{theirs}");
    assert_eq!(theirs["data"]["attributes"]["unwritable"], json!([]), "{theirs}");
    let (status, plan) = h.plan(&h.b, deployer, &tree, json!({})).await;
    assert_eq!(status, StatusCode::OK, "{plan}");
    assert_eq!(
        plan["data"]["attributes"]["digest"],
        theirs["data"]["attributes"]["digest"]
    );
    assert_eq!(
        plan["data"]["attributes"]["unwritable"].as_array().unwrap().len(),
        1,
        "{plan}"
    );
    let (status, refused) = h.apply(&h.b, deployer, &tree, &plan, json!({})).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{refused}");
    assert_eq!(refused["errors"][0]["code"], "ITEM_NOT_WRITABLE", "{refused}");
}

/// R11: a compared type the caller cannot read in full refuses the whole plan: a partial one
/// would read the hidden rows as deletes.
#[sqlx::test(migrations = false)]
async fn hidden_row_refuses_whole_plan(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let viewer = h.on_profile(&h.b, "Viewers", &["API_ACCESS", "VIEW_SETUP"]).await;
    let tree = h.tree(&h.b).await.authored();
    let (status, refused) = h.plan(&h.b, viewer, &tree, json!({})).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");
    assert_eq!(
        refused["errors"][0]["code"], "EXPORT_INCOMPLETE_VISIBILITY",
        "{refused}"
    );
}

/// R50.
mod approval {
    use super::*;

    const NEEDS_SESSION: &str = "DESTRUCTIVE_NEEDS_SESSION";

    /// An approval lets a PAT apply that digest once; the log names the approver, and the same
    /// digest later finds nothing.
    #[sqlx::test(migrations = false)]
    async fn replay_refused(pool: PgPoolOptions, connect: PgConnectOptions) {
        let h = Harness::new(pool, connect).await;
        let (tree, plan) = h.destructive_plan(&h.b).await;
        let (status, refused) = h.apply_on_pat(&h.b, h.b.admin, &tree, &plan).await;
        assert_eq!(
            (status, code(&refused)),
            (StatusCode::FORBIDDEN, NEEDS_SESSION),
            "{refused}"
        );

        let (status, approved) = h.approve(&h.b, h.b.admin, &tree, &plan).await;
        assert_eq!(status, StatusCode::CREATED, "{approved}");
        let (status, applied) = h.apply_on_pat(&h.b, h.b.admin, &tree, &plan).await;
        assert_eq!(status, StatusCode::CREATED, "{applied}");
        assert_eq!(h.approvals_left(&h.b).await, 0);
        let log = h.applies_log(&h.b).await;
        assert!(
            log.iter().any(|a| a["attributes"]["approverId"] == json!(h.b.admin)),
            "{log:?}"
        );

        // Back to the state the digest was made on: the digest is the same, the approval spent.
        let mut restored = tree.clone();
        restored.add(
            &item_path("fields", "orders.title"),
            json!({"collectionId": "orders", "name": "title", "fieldType": "STRING"}),
        );
        h.applied(&h.b, &restored, json!({})).await;
        let (status, again) = h.plan(&h.b, h.b.admin, &tree, json!({})).await;
        assert_eq!(status, StatusCode::OK, "{again}");
        assert_eq!(
            again["data"]["attributes"]["digest"],
            plan["data"]["attributes"]["digest"]
        );
        let (status, refused) = h.apply_on_pat(&h.b, h.b.admin, &tree, &again).await;
        assert_eq!(
            (status, code(&refused)),
            (StatusCode::FORBIDDEN, NEEDS_SESSION),
            "{refused}"
        );
    }

    /// Spec p4/02 C18: the tenant's `config.apply.destructive-by-pat` lets a PAT apply a
    /// destructive plan, never a service principal's token.
    #[sqlx::test(migrations = false)]
    async fn the_pat_opt_in_never_extends_to_a_service_token(pool: PgPoolOptions, connect: PgConnectOptions) {
        let h = Harness::new(pool, connect).await;
        // The opt-in first: a setting write changes the tenant, so a plan made before it is stale.
        let route = format!("/{}/api/admin/setting-values", h.b.slug);
        let opt_in = json!({"data": {"type": "setting-values", "attributes": {
            "scope": "tenant", "key": "config.apply.destructive-by-pat", "value": true}}});
        let (status, body) = h.call(Method::POST, &route, &h.b, Some(h.b.admin), Some(opt_in)).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let (tree, plan) = h.destructive_plan(&h.b).await;

        let (status, refused) = h
            .apply_on(super::super::apply_prereqs::SERVICE, &h.b, h.b.admin, &tree, &plan)
            .await;
        assert_eq!(
            (status, code(&refused)),
            (StatusCode::FORBIDDEN, NEEDS_SESSION),
            "{refused}"
        );
        let (status, applied) = h.apply_on_pat(&h.b, h.b.admin, &tree, &plan).await;
        assert_eq!(status, StatusCode::CREATED, "the opt-in serves a PAT: {applied}");
    }

    #[sqlx::test(migrations = false)]
    async fn expired_refused(pool: PgPoolOptions, connect: PgConnectOptions) {
        let h = Harness::new(pool, connect).await;
        let (tree, plan) = h.destructive_plan(&h.b).await;
        let (status, approved) = h.approve(&h.b, h.b.admin, &tree, &plan).await;
        assert_eq!(status, StatusCode::CREATED, "{approved}");
        let mut admin = h.tdb.admin().await;
        sqlx::query("UPDATE config_plan_approval SET expires_at = now() - interval '1 second'")
            .execute(&mut admin)
            .await
            .unwrap();
        let (status, refused) = h.apply_on_pat(&h.b, h.b.admin, &tree, &plan).await;
        assert_eq!(
            (status, code(&refused)),
            (StatusCode::FORBIDDEN, NEEDS_SESSION),
            "{refused}"
        );
        // A fresh approval takes the expired row's place.
        let (status, approved) = h.approve(&h.b, h.b.admin, &tree, &plan).await;
        assert_eq!(status, StatusCode::CREATED, "{approved}");
        let (status, applied) = h.apply_on_pat(&h.b, h.b.admin, &tree, &plan).await;
        assert_eq!(status, StatusCode::CREATED, "{applied}");
    }

    /// Another tenant's approval never serves, even of the exact digest.
    #[sqlx::test(migrations = false)]
    async fn other_tenant_refused(pool: PgPoolOptions, connect: PgConnectOptions) {
        let h = Harness::new(pool, connect).await;
        let (tree, plan) = h.destructive_plan(&h.b).await;
        let mut admin = h.tdb.admin().await;
        sqlx::query(
            "INSERT INTO config_plan_approval (id, tenant_id, plan_digest, approver_id, expires_at) \
             VALUES ($1, $2, $3, $4, now() + interval '1 hour')",
        )
        .bind(Uuid::now_v7())
        .bind(h.a.uuid())
        .bind(plan["data"]["attributes"]["digest"].as_str().unwrap())
        .bind(h.a.admin)
        .execute(&mut admin)
        .await
        .unwrap();
        let (status, refused) = h.apply_on_pat(&h.b, h.b.admin, &tree, &plan).await;
        assert_eq!(
            (status, code(&refused)),
            (StatusCode::FORBIDDEN, NEEDS_SESSION),
            "{refused}"
        );
        assert_eq!(h.approvals_left(&h.a).await, 1);
    }

    /// A rollback after consumption gives the approval back.
    #[sqlx::test(migrations = false)]
    async fn rollback_restores(pool: PgPoolOptions, connect: PgConnectOptions) {
        let h = Harness::new(pool, connect).await;
        let mut tree = h.tree(&h.b).await.authored();
        tree.add_orders_with_owner();
        h.applied(&h.b, &tree, json!({})).await;
        tree.remove(&item_path("fields", "orders.owner"));
        let (status, plan) = h.plan(&h.b, h.b.admin, &tree, json!({})).await;
        assert_eq!(status, StatusCode::OK, "{plan}");
        let (status, approved) = h.approve(&h.b, h.b.admin, &tree, &plan).await;
        assert_eq!(status, StatusCode::CREATED, "{approved}");
        // The write of the apply's own log row fails, after the approval is consumed.
        let mut admin = h.tdb.admin().await;
        sqlx::query("ALTER TABLE config_apply ADD CONSTRAINT refuse_for_test CHECK (outcome <> 'applied') NOT VALID")
            .execute(&mut admin)
            .await
            .unwrap();
        let (status, refused) = h.apply_on_pat(&h.b, h.b.admin, &tree, &plan).await;
        assert!(status.is_server_error(), "{refused}");
        assert_eq!(h.approvals_left(&h.b).await, 1, "the rollback restored it");
        sqlx::query("ALTER TABLE config_apply DROP CONSTRAINT refuse_for_test")
            .execute(&mut admin)
            .await
            .unwrap();
        let (status, applied) = h.apply_on_pat(&h.b, h.b.admin, &tree, &plan).await;
        assert_eq!(status, StatusCode::CREATED, "{applied}");
        assert_eq!(h.approvals_left(&h.b).await, 0);
    }

    /// An approver who no longer holds what admitted them approves nothing.
    #[sqlx::test(migrations = false)]
    async fn demoted_approver_refused(pool: PgPoolOptions, connect: PgConnectOptions) {
        let h = Harness::new(pool, connect).await;
        let approver = h
            .user(&h.b, "approver@tenant.example.com", "System Administrator")
            .await;
        let (tree, plan) = h.destructive_plan(&h.b).await;
        let (status, approved) = h.approve(&h.b, approver, &tree, &plan).await;
        assert_eq!(status, StatusCode::CREATED, "{approved}");
        h.move_to_profile(&h.b, approver, "Standard User").await;
        let (status, refused) = h.apply_on_pat(&h.b, h.b.admin, &tree, &plan).await;
        assert_eq!(
            (status, code(&refused)),
            (StatusCode::FORBIDDEN, NEEDS_SESSION),
            "{refused}"
        );
        assert_eq!(h.approvals_left(&h.b).await, 1, "nothing was spent");
    }

    /// The approver must be able to write each step, when approving and at consumption.
    #[sqlx::test(migrations = false)]
    async fn approver_must_be_able_to_write(pool: PgPoolOptions, connect: PgConnectOptions) {
        let h = Harness::new(pool, connect).await;
        let lesser = h.on_profile(&h.b, "Lesser", &SETUP).await;
        let approver = h
            .user(&h.b, "approver@tenant.example.com", "System Administrator")
            .await;
        h.rare_setting().await;
        let (mut tree, _) = h.destructive_plan(&h.b).await;
        tree.add_setting("query.page-size.default", json!(5));
        let (status, plan) = h.plan(&h.b, h.b.admin, &tree, json!({})).await;
        assert_eq!(status, StatusCode::OK, "{plan}");

        let (status, refused) = h.approve(&h.b, lesser, &tree, &plan).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{refused}");
        assert_eq!(code(&refused), "ITEM_NOT_WRITABLE", "{refused}");

        let (status, approved) = h.approve(&h.b, approver, &tree, &plan).await;
        assert_eq!(status, StatusCode::CREATED, "{approved}");
        h.move_to_profile(&h.b, approver, "Lesser").await;
        let (status, refused) = h.apply_on_pat(&h.b, h.b.admin, &tree, &plan).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{refused}");
        assert_eq!(code(&refused), "ITEM_NOT_WRITABLE", "{refused}");
    }

    /// An approval takes a session, and no generic route reads or writes one.
    #[sqlx::test(migrations = false)]
    async fn no_generic_route(pool: PgPoolOptions, connect: PgConnectOptions) {
        let h = Harness::new(pool, connect).await;
        let (tree, plan) = h.destructive_plan(&h.b).await;
        let path = approvals(&h.b);
        let body = Some(approval_body(&tree, &plan));
        let (status, refused) = pat(&h, Method::POST, &path, &h.b, h.b.admin, body).await;
        assert_eq!(
            (status, code(&refused)),
            (StatusCode::FORBIDDEN, NEEDS_SESSION),
            "{refused}"
        );

        for name in ["config-plan-approvals", "config_plan_approval", "config-approvals"] {
            let path = api_path(&h.b, name);
            let (status, body) = h.get(&path, &h.b, h.b.admin).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{name}: {body}");
            let (status, body) = h.post(&h.b, h.b.admin, name, json!({"planDigest": "x"})).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{name}: {body}");
        }
    }
}
