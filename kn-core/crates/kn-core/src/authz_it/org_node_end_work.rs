//! Kn-dev spec p9/12 R17–R19 on the core process as `serve` wires it: a suspension ends the
//! subtree's unfinished flow runs and bulk jobs at once, through the process's own job workers.
//! The tree and people are [`super::node_admin::Tree`]'s, in tenant `b`.

use core_org_tree::node_events::{END_WORK_KIND, end_work_job};
use kn_jobs::{JobQueue, NodeContext};

use super::node_admin::Tree;
use super::*;

const ENDED: &str = "work.org-context-ended";

impl Harness {
    /// A root flow run at `node` acting through `assignment`, bound `seconds` from now, `RUNNING`.
    pub(super) async fn run_bound(&self, node: Uuid, assignment: Uuid, seconds: i64) -> Uuid {
        let id = Uuid::now_v7();
        let mut admin = self.tdb.admin().await;
        sqlx::query(
            "INSERT INTO flow_run (id, tenant_id, flow_name, flow_display_name, flow_version, status, trigger, \
             actor_source, root_run_id, org_node_id, org_assignment_id, bound_at) \
             VALUES ($1, $2, 'f', 'f', 1, 'RUNNING', '{\"type\": \"manual\"}', 'CALLER', $1, $3, $4, \
                     now() + make_interval(secs => $5))",
        )
        .bind(id)
        .bind(self.b.uuid())
        .bind(node)
        .bind(assignment)
        .bind(seconds as f64)
        .execute(&mut admin)
        .await
        .unwrap();
        id
    }

    /// A `QUEUED` bulk job at `node` acting through `assignment`, bound `seconds` from now.
    async fn bulk_bound(&self, node: Uuid, assignment: Uuid, seconds: i64) -> Uuid {
        let id = Uuid::now_v7();
        let mut admin = self.tdb.admin().await;
        sqlx::query(
            "INSERT INTO bulk_job (id, tenant_id, operation, collection, collection_ref_id, format, file_bytes, \
             status, rows_total, org_node_id, org_assignment_id, bound_at) \
             VALUES ($1, $2, 'insert', 'contacts', $1, 'csv', 1, 'QUEUED', 1, $3, $4, \
                     now() + make_interval(secs => $5))",
        )
        .bind(id)
        .bind(self.b.uuid())
        .bind(node)
        .bind(assignment)
        .bind(seconds as f64)
        .execute(&mut admin)
        .await
        .unwrap();
        id
    }

    pub(super) async fn run_status(&self, run: Uuid) -> (String, Value) {
        let mut admin = self.tdb.admin().await;
        sqlx::query_as("SELECT status, coalesce(error, 'null'::jsonb) FROM flow_run WHERE tenant_id = $1 AND id = $2")
            .bind(self.b.uuid())
            .bind(run)
            .fetch_one(&mut admin)
            .await
            .unwrap()
    }

    async fn bulk_status(&self, job: Uuid) -> (String, Option<String>) {
        let mut admin = self.tdb.admin().await;
        sqlx::query_as("SELECT status, error_code FROM bulk_job WHERE tenant_id = $1 AND id = $2")
            .bind(self.b.uuid())
            .bind(job)
            .fetch_one(&mut admin)
            .await
            .unwrap()
    }

    /// Waits until no end-work job of `b` is queued: every one ran.
    async fn end_work_settled(&self) {
        for _ in 0..300 {
            let mut admin = self.tdb.admin().await;
            let left: i64 = sqlx::query_scalar("SELECT count(*) FROM job_queue WHERE tenant_id = $1 AND kind = $2")
                .bind(self.b.uuid())
                .bind(END_WORK_KIND)
                .fetch_one(&mut admin)
                .await
                .unwrap();
            if left == 0 {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("the end-work job never ran");
    }

    /// Enqueues an end-work job for `node` as a node write would.
    async fn enqueue_end_work(&self, node: Uuid) {
        let scope = self.scope(&self.b).await;
        let mut tx = self
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
        let system = NodeContext::system(scope.id(), "org-node-end-work");
        JobQueue::core()
            .enqueue(&mut tx, &system, end_work_job(node))
            .await
            .unwrap();
        tx.commit().await.unwrap();
    }

    /// A status `PATCH` of `node` by `b`'s admin.
    async fn node_status(&self, node: Uuid, status: &str) {
        let body = json!({"data": {"type": "org-nodes", "id": node, "attributes": {"status": status}}});
        let (code, answer) = self
            .call(
                Method::PATCH,
                &api_path(&self.b, &format!("org-nodes/{node}")),
                &self.b,
                Some(self.b.admin),
                Some(body),
            )
            .await;
        assert_eq!(code, StatusCode::OK, "{answer}");
    }

    /// The node's cutoff is a whole second in the past of anything bound after it.
    async fn next_second(&self) {
        tokio::time::sleep(Duration::from_millis(1100)).await;
    }
}

/// R17: a suspension ends the subtree's unfinished runs (`Flow.OrgContextEnded`, reason
/// `node-suspended`) and bulk jobs (`ORG_CONTEXT_ENDED`), each audited; work outside the subtree
/// and finished work stay as they were.
#[sqlx::test(migrations = false)]
async fn ends_runs_and_bulk_jobs(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let tree = Tree::new(&h).await;
    let a = tree.member_at_north_1;
    let run = h.run_bound(tree.north_1, a, -5).await;
    let job = h.bulk_bound(tree.north_1, a, -5).await;
    let outside = h.run_bound(tree.south, a, -5).await;
    h.node_status(tree.north, "SUSPENDED").await;
    h.end_work_settled().await;

    let (status, error) = h.run_status(run).await;
    assert_eq!(status, "FAILED");
    assert_eq!(error["name"], "Flow.OrgContextEnded", "{error}");
    assert_eq!(error["details"]["reason"], "node-suspended", "{error}");
    assert_eq!(
        h.bulk_status(job).await,
        ("FAILED".to_owned(), Some("ORG_CONTEXT_ENDED".to_owned()))
    );
    assert_eq!(h.run_status(outside).await.0, "RUNNING");
    let events = h.events(ENDED).await;
    let mut kinds: Vec<String> = events
        .iter()
        .filter(|e| e.details["reason"] == "node-suspended")
        .map(|e| e.details["kind"].as_str().unwrap().to_owned())
        .collect();
    kinds.sort();
    assert_eq!(kinds, ["bulk-job", "flow-run"]);
}

/// R17: a run another transaction holds is skipped; its own next hop ends it.
#[sqlx::test(migrations = false)]
async fn skips_a_locked_run(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let tree = Tree::new(&h).await;
    let a = tree.member_at_north_1;
    let held = h.run_bound(tree.north_1, a, -5).await;
    let free = h.run_bound(tree.north_1, a, -5).await;
    let mut holder = h.tdb.admin().await;
    sqlx::query("BEGIN").execute(&mut holder).await.unwrap();
    sqlx::query("SELECT 1 FROM flow_run WHERE id = $1 FOR UPDATE")
        .bind(held)
        .execute(&mut holder)
        .await
        .unwrap();
    h.node_status(tree.north, "SUSPENDED").await;
    h.end_work_settled().await;
    sqlx::query("ROLLBACK").execute(&mut holder).await.unwrap();
    assert_eq!(h.run_status(free).await.0, "FAILED");
    assert_eq!(h.run_status(held).await.0, "RUNNING");
}

/// R17 (02 R30's second case): a move under an effectively suspended node ends the moved
/// node's work.
#[sqlx::test(migrations = false)]
async fn a_move_under_a_suspended_node_enqueues_it(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let tree = Tree::new(&h).await;
    h.node_status(tree.south, "SUSPENDED").await;
    h.end_work_settled().await;
    let kind = json!({"data": {"type": "org-node-types", "attributes":
        {"name": "office", "displayName": "Office", "allowedParents": ["region"]}}});
    let (status, body) = h
        .call(
            Method::POST,
            &api_path(&h.b, "org-node-types"),
            &h.b,
            Some(h.b.admin),
            Some(kind),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let office = json!({"data": {"type": "org-nodes", "attributes": {"name": "Office", "nodeType": "office"},
        "relationships": {"parent": {"data": {"type": "org-nodes", "id": tree.north}}}}});
    let (status, body) = h
        .call(
            Method::POST,
            &api_path(&h.b, "org-nodes"),
            &h.b,
            Some(h.b.admin),
            Some(office),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let office = crate::testing::parse_any(body["data"]["id"].as_str().unwrap()).unwrap();
    let run = h.run_bound(office, tree.member_at_north_1, -5).await;
    let moved = json!({"data": {"type": "org-nodes", "id": office,
        "relationships": {"parent": {"data": {"type": "org-nodes", "id": tree.south}}}}});
    let (status, body) = h
        .call(
            Method::PATCH,
            &api_path(&h.b, &format!("org-nodes/{office}")),
            &h.b,
            Some(h.b.admin),
            Some(moved),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    h.end_work_settled().await;
    assert_eq!(h.run_status(run).await.0, "FAILED");
}

/// R17: the job pages in batches of `retention.batch-size`, each in its own transaction, until
/// every row is ended.
#[sqlx::test(migrations = false)]
async fn pages_in_batches(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::with_settings(pool, connect, &[("retention.batch-size", "2")]).await;
    let tree = Tree::new(&h).await;
    let mut runs = Vec::new();
    for _ in 0..5 {
        runs.push(h.run_bound(tree.north_1, tree.member_at_north_1, -5).await);
    }
    let mut jobs = Vec::new();
    for _ in 0..3 {
        jobs.push(h.bulk_bound(tree.north, tree.at_north.assignment, -5).await);
    }
    h.node_status(tree.north, "SUSPENDED").await;
    h.end_work_settled().await;
    for run in runs {
        assert_eq!(h.run_status(run).await.0, "FAILED");
    }
    for job in jobs {
        assert_eq!(h.bulk_status(job).await.0, "FAILED");
    }
}

/// R19: the job reads the effective cutoff, never the status: after a resume, a job still ends
/// the work bound before the suspension, and leaves work bound after it.
#[sqlx::test(migrations = false)]
async fn reads_the_cutoff_not_the_status(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let tree = Tree::new(&h).await;
    let a = tree.member_at_north_1;
    h.node_status(tree.north, "SUSPENDED").await;
    h.end_work_settled().await;
    h.node_status(tree.north, "ACTIVE").await;
    let before = h.run_bound(tree.north_1, a, -30).await;
    let bulk_before = h.bulk_bound(tree.north_1, a, -30).await;
    h.next_second().await;
    let after = h.run_bound(tree.north_1, a, 0).await;
    h.enqueue_end_work(tree.north).await;
    h.end_work_settled().await;
    assert_eq!(h.run_status(before).await.0, "FAILED");
    assert_eq!(h.bulk_status(bulk_before).await.0, "FAILED");
    assert_eq!(h.run_status(after).await.0, "RUNNING");
}

/// R19: a second job for the same node ends nothing more.
#[sqlx::test(migrations = false)]
async fn a_second_job_ends_nothing_more(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let tree = Tree::new(&h).await;
    let run = h.run_bound(tree.north_1, tree.member_at_north_1, -5).await;
    h.node_status(tree.north, "SUSPENDED").await;
    h.end_work_settled().await;
    assert_eq!(h.run_status(run).await.0, "FAILED");
    let first = h.events(ENDED).await.len();
    h.next_second().await;
    let later = h.run_bound(tree.north_1, tree.member_at_north_1, 0).await;
    h.enqueue_end_work(tree.north).await;
    h.end_work_settled().await;
    assert_eq!(h.run_status(later).await.0, "RUNNING");
    assert_eq!(h.events(ENDED).await.len(), first);
}
