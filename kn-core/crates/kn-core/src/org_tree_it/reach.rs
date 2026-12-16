//! Kn-dev spec p10/10 on the org tree: an assignment's extra nodes widen the reach (R12, R15),
//! the closure index serves the extras branch (R20), an approval's covering counts them and a
//! `runAs` covering does not (R9), and every row write leaves its security audit event (R19).

use core_org_tree::{Reach, hop};

use super::*;

const EXTRAS: &str = core_org_tree::extras::EXTRAS;

impl Fixture {
    /// An extra node row: `assignment` also reaches `node` with `access`.
    async fn extra(&self, t: &Tenant, assignment: Uuid, node: Uuid, access: &str) -> Result<Record, WriteError> {
        self.create(
            t,
            EXTRAS,
            json!({"assignment": assignment.to_string(), "node": node.to_string(), "access": access}),
        )
        .await
    }

    /// A transaction bound at `node` through `assignment`.
    async fn bound(&self, t: &Tenant, node: Uuid, assignment: Uuid) -> TenantTx<'_> {
        self.db
            .begin_tenant(&t.scope, kn_db::NodeBinding::assigned(node, assignment))
            .await
            .unwrap()
    }

    /// The tenant's `org-assignment-node.*` audit events, (event type, details), in write order.
    async fn extra_audits(&self, t: &Tenant) -> Vec<(String, Value)> {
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
            .filter(|e| {
                e["eventType"]
                    .as_str()
                    .is_some_and(|t| t.starts_with("org-assignment-node."))
            })
            .map(|e| {
                (
                    e["eventType"].as_str().unwrap().to_owned(),
                    e["payload"]["details"].clone(),
                )
            })
            .collect()
    }
}

/// R12, R15: the reach is the bound node's subtree plus the extras' subtrees, as ids up to the
/// array maximum.
#[sqlx::test(migrations = false)]
async fn reach_is_own_subtree_plus_live_extras(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    for t in f.tenants() {
        f.types(&t).await;
        let north = f.node(&t, "North", "region", t.root).await;
        let south = f.node(&t, "South", "region", t.root).await;
        let site = f.node(&t, "Site", "site", south).await;
        let (_, assignment) = f
            .member_at(&t, &format!("m{}@example.com", Uuid::now_v7()), north)
            .await;

        let mut tx = f.bound(&t, north, assignment).await;
        let alone = core_org_tree::reach(&mut tx, false, 2048).await.unwrap();
        tx.rollback().await.unwrap();
        assert_eq!(alone, Reach::Nodes(vec![north]), "{:?}", t.mode);

        f.extra(&t, assignment, south, "read").await.unwrap();
        let mut tx = f.bound(&t, north, assignment).await;
        let widened = core_org_tree::reach(&mut tx, false, 2048).await.unwrap();
        let mut expect = vec![north, south, site];
        expect.sort_unstable();
        assert_eq!(widened, Reach::Nodes(expect), "{:?}", t.mode);
        tx.rollback().await.unwrap();

        // A suspended extra node reaches nothing.
        f.update(&t, NODES, south, json!({"status": "SUSPENDED"}))
            .await
            .unwrap();
        let mut tx = f.bound(&t, north, assignment).await;
        let suspended = core_org_tree::reach(&mut tx, false, 2048).await.unwrap();
        tx.rollback().await.unwrap();
        assert_eq!(suspended, Reach::Nodes(vec![north]), "{:?}", t.mode);
    }
}

/// R15, R20: above `org-tree.reach-array-max` the reach is the closure subquery with the extras'
/// branch, and below it the union is an array.
#[sqlx::test(migrations = false)]
async fn extras_above_array_max_use_the_subquery(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let t = f.a.clone();
    f.types(&t).await;
    let north = f.node(&t, "North", "region", t.root).await;
    let south = f.node(&t, "South", "region", t.root).await;
    f.node(&t, "Site", "site", south).await;
    let (_, assignment) = f.member_at(&t, "member@example.com", north).await;
    f.extra(&t, assignment, south, "read").await.unwrap();

    let mut tx = f.bound(&t, north, assignment).await;
    let past = core_org_tree::reach(&mut tx, false, 2).await.unwrap();
    assert_eq!(
        past,
        Reach::Subtree {
            node: north,
            up: false,
            assignment: Some(assignment)
        }
    );
    let at = core_org_tree::reach(&mut tx, false, 3).await.unwrap();
    assert!(matches!(at, Reach::Nodes(ids) if ids.len() == 3));
    tx.rollback().await.unwrap();

    // An assignment with no live extras keeps the plain subtree form past the maximum.
    let (_, plain) = f.member_at(&t, "plain@example.com", south).await;
    let mut tx = f.bound(&t, south, plain).await;
    let past = core_org_tree::reach(&mut tx, false, 1).await.unwrap();
    assert_eq!(
        past,
        Reach::Subtree {
            node: south,
            up: false,
            assignment: None
        }
    );
    tx.rollback().await.unwrap();
}

/// R20: the extras branch reads the closure through an index: with sequential scans off the plan
/// still exists and names an index scan of `org_node_closure`, never a scan of the whole table.
#[sqlx::test(migrations = false)]
async fn reach_with_extras_uses_the_closure_index(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let t = f.a.clone();
    f.types(&t).await;
    let north = f.node(&t, "North", "region", t.root).await;
    let south = f.node(&t, "South", "region", t.root).await;
    f.node(&t, "Site", "site", south).await;
    let (_, assignment) = f.member_at(&t, "member@example.com", north).await;
    f.extra(&t, assignment, south, "read").await.unwrap();

    let mut tx = f.bound(&t, north, assignment).await;
    sqlx::query("SET LOCAL enable_seqscan = off")
        .execute(tx.conn())
        .await
        .unwrap();
    let subquery = kn_db::policy::extras_subquery("$1", "$2", false);
    // A test-only leak makes the text `'static`, the only form `query` takes besides a literal.
    let sql: &'static str = Box::leak(format!("EXPLAIN {subquery}").into_boxed_str());
    let plan: Vec<String> = sqlx::query_scalar(sql)
        .bind(t.scope.id().as_uuid())
        .bind(assignment)
        .fetch_all(tx.conn())
        .await
        .unwrap();
    tx.rollback().await.unwrap();
    let plan = plan.join("\n");
    assert!(
        plan.contains("Index") && plan.contains("org_node_closure"),
        "no closure index in the plan:\n{plan}"
    );
    assert!(
        !plan.contains("Seq Scan on org_node_closure"),
        "the closure is scanned whole:\n{plan}"
    );
}

/// R9: an approval's covering counts a live extra node of the user's assignment; `runAs`'s
/// covering never does; an expired or suspended extra covers nothing.
#[sqlx::test(migrations = false)]
async fn approval_covering_counts_extras_and_run_as_does_not(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    for t in f.tenants() {
        f.types(&t).await;
        let north = f.node(&t, "North", "region", t.root).await;
        let south = f.node(&t, "South", "region", t.root).await;
        let site = f.node(&t, "Site", "site", south).await;
        let (user, assignment) = f
            .member_at(&t, &format!("m{}@example.com", Uuid::now_v7()), north)
            .await;

        let mut tx = f.begin(&t).await;
        assert!(hop::covering(&mut tx, user, site).await.unwrap().is_none());
        assert!(hop::covering_with_extras(&mut tx, user, site).await.unwrap().is_none());
        tx.rollback().await.unwrap();

        let row = f.extra(&t, assignment, south, "read").await.unwrap();
        let mut tx = f.begin(&t).await;
        assert!(
            hop::covering(&mut tx, user, site).await.unwrap().is_none(),
            "runAs never counts an extra: {:?}",
            t.mode
        );
        let found = hop::covering_with_extras(&mut tx, user, site).await.unwrap();
        assert_eq!(found.map(|(a, _)| a), Some(assignment), "{:?}", t.mode);
        // Its own node still covers through both forms.
        assert!(hop::covering(&mut tx, user, north).await.unwrap().is_some());
        tx.rollback().await.unwrap();

        // An expired row covers nothing.
        let mut admin = f.tdb.admin().await;
        sqlx::query("UPDATE org_assignment_node SET expires_at = now() - interval '1 minute' WHERE id = $1")
            .bind(id_of(&row))
            .execute(&mut admin)
            .await
            .unwrap();
        drop(admin);
        let mut tx = f.begin(&t).await;
        assert!(hop::covering_with_extras(&mut tx, user, site).await.unwrap().is_none());
        tx.rollback().await.unwrap();

        // A live row under a suspended node covers nothing.
        let mut admin = f.tdb.admin().await;
        sqlx::query("UPDATE org_assignment_node SET expires_at = NULL WHERE id = $1")
            .bind(id_of(&row))
            .execute(&mut admin)
            .await
            .unwrap();
        drop(admin);
        f.update(&t, NODES, south, json!({"status": "SUSPENDED"}))
            .await
            .unwrap();
        let mut tx = f.begin(&t).await;
        assert!(hop::covering_with_extras(&mut tx, user, site).await.unwrap().is_none());
        tx.rollback().await.unwrap();
    }
}

/// R19: each row write leaves its event in its own transaction: created, updated with the
/// changed field names, deleted. Details name ids and the access, never a name.
#[sqlx::test(migrations = false)]
async fn extra_row_writes_emit_security_events(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let t = f.a.clone();
    f.types(&t).await;
    let north = f.node(&t, "North", "region", t.root).await;
    let south = f.node(&t, "South", "region", t.root).await;
    let (_, assignment) = f.member_at(&t, "member@example.com", north).await;

    let row = f.extra(&t, assignment, south, "read").await.unwrap();
    let id = id_of(&row);
    f.update(&t, EXTRAS, id, json!({"access": "write"})).await.unwrap();
    f.delete(&t, EXTRAS, id).await.unwrap();

    let events = f.extra_audits(&t).await;
    let kinds: Vec<&str> = events.iter().map(|(k, _)| k.as_str()).collect();
    assert_eq!(
        kinds,
        [
            "org-assignment-node.created",
            "org-assignment-node.updated",
            "org-assignment-node.deleted"
        ]
    );
    for (_, details) in &events {
        assert_eq!(details["assignment"], json!(assignment));
        assert_eq!(details["node"], json!(south));
        assert!(
            details
                .as_object()
                .unwrap()
                .keys()
                .all(|k| !k.contains("name") && !k.contains("source"))
        );
    }
    assert_eq!(events[0].1["access"], "read");
    assert_eq!(events[1].1["access"], "write");
    assert_eq!(events[1].1["fields"], json!(["access"]));

    // A refused write (a node inside the assignment's own subtree) leaves no event.
    let before = f.extra_audits(&t).await.len();
    let refused = f.extra(&t, assignment, north, "read").await.unwrap_err();
    assert!(!fields(&refused).is_empty());
    assert_eq!(f.extra_audits(&t).await.len(), before);
}
