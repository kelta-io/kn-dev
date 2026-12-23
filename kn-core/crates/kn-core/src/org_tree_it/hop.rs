//! Kn-dev spec p9/06 R3, R63, R22 on the org tree: the hop check every unit of node work runs,
//! and the node and type delete guards that unfinished work and fan-outs hold.

use core_org_tree::hop;
use kn_jobs::{EndReason, NodeContext};

use super::*;

impl Fixture {
    /// The context of `assignment` at `node`, bound now, made in a root transaction.
    async fn context(&self, t: &Tenant, node: Uuid, assignment: Option<Uuid>) -> NodeContext {
        let mut tx = self.begin(t).await;
        let now = jiff::Timestamp::now();
        let context = NodeContext::narrowed(&mut tx, node, assignment, now).await.unwrap();
        tx.rollback().await.unwrap();
        context
    }

    /// R3's answer for `context` acting as `actor`, in a transaction bound at its node.
    async fn hop(&self, t: &Tenant, context: &NodeContext, actor: Option<Uuid>) -> Option<EndReason> {
        let mut tx = self.db.begin_tenant(&t.scope, context.binding()).await.unwrap();
        let answer = hop::check(&mut tx, context, actor).await.unwrap();
        tx.rollback().await.unwrap();
        answer
    }

    /// A member holding a `Standard User` assignment at `node`: (user, assignment).
    pub(super) async fn member_at(&self, t: &Tenant, email: &str, node: Uuid) -> (Uuid, Uuid) {
        let user = self.member(t, email, None).await;
        let assignment = self.assignment(t, user, node, "Standard User").await;
        (user, assignment)
    }

    /// Sets the assignment's status as the platform (its own hooks are slice 02's).
    async fn assignment_status(&self, t: &Tenant, assignment: Uuid, status: &str) {
        let mut admin = self.tdb.admin().await;
        sqlx::query(
            "UPDATE org_assignment SET status = $3, \
                    access_cutoff_at = CASE WHEN $3 = 'SUSPENDED' THEN now() ELSE access_cutoff_at END \
             WHERE tenant_id = $1 AND id = $2",
        )
        .bind(t.scope.id().as_uuid())
        .bind(assignment)
        .bind(status)
        .execute(&mut admin)
        .await
        .unwrap();
    }

    /// A flow run at `node` with `status`, written as the platform.
    async fn run_at(&self, t: &Tenant, node: Uuid, assignment: Uuid, status: &str) -> Uuid {
        let id = Uuid::now_v7();
        let mut admin = self.tdb.admin().await;
        sqlx::query(
            "INSERT INTO flow_run (id, tenant_id, flow_name, flow_display_name, flow_version, status, trigger, \
             actor_source, root_run_id, org_node_id, org_assignment_id, bound_at) \
             VALUES ($1, $2, 'f', 'f', 1, $3, '{\"type\": \"manual\"}', 'CALLER', $1, $4, $5, now())",
        )
        .bind(id)
        .bind(t.scope.id().as_uuid())
        .bind(status)
        .bind(node)
        .bind(assignment)
        .execute(&mut admin)
        .await
        .unwrap();
        id
    }
}

/// R3 (a)–(d): a live context passes; each broken part ends it with its reason.
#[sqlx::test(migrations = false)]
async fn each_check_names_its_reason(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let t = f.a.clone();
    f.types(&t).await;
    let north = f.node(&t, "North", "region", t.root).await;
    let south = f.node(&t, "South", "region", t.root).await;
    let site = f.node(&t, "Site", "site", north).await;
    let (user, assignment) = f.member_at(&t, "member@example.com", north).await;

    let at_site = f.context(&t, site, Some(assignment)).await;
    assert_eq!(f.hop(&t, &at_site, Some(user)).await, None, "a live context passes");
    // (c): another actor's assignment is not this work's.
    let other = f.member(&t, "other@example.com", None).await;
    assert_eq!(f.hop(&t, &at_site, Some(other)).await, Some(EndReason::AssignmentEnded));

    // (d): a move of the site out from under the assignment's node.
    f.update(&t, NODES, site, json!({"parent": south.to_string()}))
        .await
        .unwrap();
    assert_eq!(f.hop(&t, &at_site, Some(user)).await, Some(EndReason::OutOfReach));
    // A move within the assignment's reach passes.
    let (user2, assignment2) = f.member_at(&t, "root@example.com", t.root).await;
    let at_root_site = f.context(&t, site, Some(assignment2)).await;
    assert_eq!(f.hop(&t, &at_root_site, Some(user2)).await, None, "moved within reach");

    // (b): a suspended ancestor ends it.
    f.update(&t, NODES, south, json!({"status": "SUSPENDED"}))
        .await
        .unwrap();
    assert_eq!(
        f.hop(&t, &at_root_site, Some(user2)).await,
        Some(EndReason::NodeSuspended)
    );

    // (c): a suspended assignment ends it.
    let at_north = f.context(&t, north, Some(assignment)).await;
    assert_eq!(f.hop(&t, &at_north, Some(user)).await, None);
    f.assignment_status(&t, assignment, "SUSPENDED").await;
    assert_eq!(f.hop(&t, &at_north, Some(user)).await, Some(EndReason::AssignmentEnded));
}

/// R3 (b), R4: a resume revives no work bound before the suspension; work bound after it passes.
#[sqlx::test(migrations = false)]
async fn cutoff_after_resume(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let t = f.a.clone();
    f.types(&t).await;
    let north = f.node(&t, "North", "region", t.root).await;
    let (user, assignment) = f.member_at(&t, "member@example.com", north).await;
    let before = f.context(&t, north, Some(assignment)).await;
    f.update(&t, NODES, north, json!({"status": "SUSPENDED"}))
        .await
        .unwrap();
    f.update(&t, NODES, north, json!({"status": "ACTIVE"})).await.unwrap();
    assert_eq!(f.hop(&t, &before, Some(user)).await, Some(EndReason::NodeSuspended));
    // Cutoffs compare in whole seconds: work bound in a later second passes.
    tokio::time::sleep(Duration::from_millis(1100)).await;
    let after = f.context(&t, north, Some(assignment)).await;
    assert_eq!(f.hop(&t, &after, Some(user)).await, None);
}

/// R3 (a): system work checks only that its node exists; a deleted node ends any work.
#[sqlx::test(migrations = false)]
async fn system_work_checks_only_existence(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let t = f.a.clone();
    f.types(&t).await;
    let system = NodeContext::system(t.scope.id(), "test");
    assert_eq!(f.hop(&t, &system, None).await, None);
    let north = f.node(&t, "North", "region", t.root).await;
    let (user, assignment) = f.member_at(&t, "member@example.com", north).await;
    let at_north = f.context(&t, north, Some(assignment)).await;
    let mut admin = f.tdb.admin().await;
    sqlx::query("DELETE FROM org_assignment WHERE id = $1")
        .bind(assignment)
        .execute(&mut admin)
        .await
        .unwrap();
    drop(admin);
    assert_eq!(f.hop(&t, &at_north, Some(user)).await, Some(EndReason::AssignmentEnded));
    f.delete(&t, NODES, north).await.unwrap();
    assert_eq!(f.hop(&t, &at_north, Some(user)).await, Some(EndReason::NodeDeleted));
}

/// R2: a context cannot narrow outside the transaction's reach, or below the root without an
/// assignment.
#[sqlx::test(migrations = false)]
async fn narrowed_stays_in_reach(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let t = f.a.clone();
    f.types(&t).await;
    let north = f.node(&t, "North", "region", t.root).await;
    let south = f.node(&t, "South", "region", t.root).await;
    let (_, assignment) = f.member_at(&t, "member@example.com", north).await;
    let now = jiff::Timestamp::now();
    let mut tx =
        f.db.begin_tenant(&t.scope, kn_db::NodeBinding::node(north))
            .await
            .unwrap();
    assert!(
        NodeContext::narrowed(&mut tx, north, Some(assignment), now)
            .await
            .is_ok()
    );
    assert!(matches!(
        NodeContext::narrowed(&mut tx, south, Some(assignment), now).await,
        Err(kn_jobs::ContextError::OutOfReach)
    ));
    assert!(matches!(
        NodeContext::narrowed(&mut tx, north, None, now).await,
        Err(kn_jobs::ContextError::OutOfReach)
    ));
    tx.rollback().await.unwrap();
}

/// R63: an unfinished run holds its node; a finished one does not.
#[sqlx::test(migrations = false)]
async fn unfinished_run_blocks(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let t = f.a.clone();
    f.types(&t).await;
    let north = f.node(&t, "North", "region", t.root).await;
    let south = f.node(&t, "South", "region", t.root).await;
    let (_, assignment) = f.member_at(&t, "member@example.com", north).await;
    let (_, at_south) = f.member_at(&t, "south@example.com", south).await;
    let waiting = f.run_at(&t, north, assignment, "WAITING").await;
    // The assignment alone holds the node too: remove it, so only the run is left.
    let mut admin = f.tdb.admin().await;
    sqlx::query("DELETE FROM org_assignment WHERE id = ANY($1)")
        .bind(vec![assignment, at_south])
        .execute(&mut admin)
        .await
        .unwrap();
    drop(admin);
    let refused = f.delete(&t, NODES, north).await.unwrap_err();
    assert_eq!(conflict(&refused), "IN_USE");
    let WriteError::Conflict { meta, .. } = &refused else {
        unreachable!()
    };
    assert_eq!(meta["dependants"][0]["type"], json!("flow-runs"), "{meta:?}");
    assert_eq!(
        meta["dependants"][0]["key"],
        json!(kn_wire_id::encode(kn_wire_id::Prefix::parse("frn").unwrap(), waiting))
    );

    // finished_run_does_not_block
    f.run_at(&t, south, at_south, "SUCCEEDED").await;
    f.delete(&t, NODES, south).await.unwrap();
}

/// R22: a type a schedule's fan-out names is not deleted.
#[sqlx::test(migrations = false)]
async fn fan_out_type_is_in_use(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let t = f.a.clone();
    let customer = f.node_type(&t, "customer", &["root"]).await;
    let mut admin = f.tdb.admin().await;
    sqlx::query(
        "INSERT INTO scheduled_job (id, tenant_id, name, job_type, parameters, cron, time_zone, active, overlap, \
         missed_runs, fan_out, updated_at) \
         VALUES (gen_random_uuid(), $1, 'nightly', 'core.job-runs.retention', '{}', '0 3 * * *', 'UTC', false, \
         'skip', 'once', '{\"nodeType\": \"customer\"}', now())",
    )
    .bind(t.scope.id().as_uuid())
    .execute(&mut admin)
    .await
    .unwrap();
    drop(admin);
    let refused = f.delete(&t, TYPES, customer).await.unwrap_err();
    assert_eq!(conflict(&refused), "IN_USE");
    let WriteError::Conflict { meta, .. } = &refused else {
        unreachable!()
    };
    assert_eq!(meta["dependants"][0]["type"], json!("scheduled-jobs"), "{meta:?}");
}
