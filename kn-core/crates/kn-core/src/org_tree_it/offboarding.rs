//! Kn-dev spec p9/12 R23, R24, R26, R28, R57 on the org tree: an offboarding's start, the freeze it
//! puts on a subtree's nodes, its cancel and the compare-and-set of its steps. Every test runs for
//! both tenants (RLS and predicate only) and checks the freeze never reaches the other tenant or a
//! node outside the subtree.

use core_org_tree::lifecycle::{self, Refusal, Requester, status};

use super::*;

/// A frozen subtree: `region` (offboarded) with `site` under it, and `other` beside it.
struct Frozen {
    region: Uuid,
    site: Uuid,
    other: Uuid,
    offboarding: Uuid,
}

impl Fixture {
    /// The tenant admin as a requester: its user and root assignment.
    async fn requester(&self, t: &Tenant) -> Requester {
        let Actor::User { user_id, .. } = &t.actor else {
            panic!("the admin is a user")
        };
        let mut admin = self.tdb.admin().await;
        let assignment: Uuid = sqlx::query_scalar(
            "SELECT id FROM org_assignment WHERE tenant_id = $1 AND user_id = $2 AND org_node_id = $1",
        )
        .bind(t.scope.id().as_uuid())
        .bind(user_id)
        .fetch_one(&mut admin)
        .await
        .unwrap();
        Requester {
            user: *user_id,
            assignment,
        }
    }

    /// R23 for `node`, committed or refused.
    async fn start(&self, t: &Tenant, node: Uuid) -> Result<Uuid, Refusal> {
        let requester = self.requester(t).await;
        let mut tx = self.begin(t).await;
        match lifecycle::start(&mut tx, node, requester, Duration::from_secs(5)).await {
            Ok(started) => {
                tx.commit().await.unwrap();
                Ok(started.id)
            }
            Err(refusal) => {
                tx.rollback().await.unwrap();
                Err(refusal)
            }
        }
    }

    /// R28 for `id`, committed or refused.
    async fn cancel(&self, t: &Tenant, id: Uuid) -> Result<lifecycle::Cancelled, Refusal> {
        let mut tx = self.begin(t).await;
        match lifecycle::cancel(&mut tx, id, Duration::from_secs(5)).await {
            Ok(cancelled) => {
                tx.commit().await.unwrap();
                Ok(cancelled)
            }
            Err(refusal) => {
                tx.rollback().await.unwrap();
                Err(refusal)
            }
        }
    }

    /// `region` suspended and offboarded, `site` under it, `other` beside it.
    async fn frozen(&self, t: &Tenant) -> Frozen {
        self.types(t).await;
        let region = self.node(t, "North", "region", t.root).await;
        let site = self.node(t, "Oslo", "site", region).await;
        let other = self.node(t, "South", "region", t.root).await;
        self.update(t, NODES, region, json!({"status": "SUSPENDED"}))
            .await
            .unwrap();
        let offboarding = self.start(t, region).await.unwrap();
        Frozen {
            region,
            site,
            other,
            offboarding,
        }
    }

    /// The offboarding's status, read as the platform.
    async fn offboarding_status(&self, t: &Tenant, id: Uuid) -> String {
        let mut admin = self.tdb.admin().await;
        sqlx::query_scalar("SELECT status FROM org_node_offboarding WHERE tenant_id = $1 AND id = $2")
            .bind(t.scope.id().as_uuid())
            .bind(id)
            .fetch_one(&mut admin)
            .await
            .unwrap()
    }

    /// The node's row as JSON, read as the platform.
    async fn node_row(&self, t: &Tenant, id: Uuid) -> Value {
        let mut admin = self.tdb.admin().await;
        sqlx::query_scalar("SELECT to_jsonb(n) FROM org_node n WHERE tenant_id = $1 AND id = $2")
            .bind(t.scope.id().as_uuid())
            .bind(id)
            .fetch_one(&mut admin)
            .await
            .unwrap()
    }

    /// Sets the offboarding's status as the platform, as a later step would.
    async fn set_offboarding_status(&self, t: &Tenant, id: Uuid, to: &str) {
        let mut admin = self.tdb.admin().await;
        sqlx::query("UPDATE org_node_offboarding SET status = $3 WHERE tenant_id = $1 AND id = $2")
            .bind(t.scope.id().as_uuid())
            .bind(id)
            .bind(to)
            .execute(&mut admin)
            .await
            .unwrap();
    }
}

/// The stored id of the offboarding a refusal names: `meta` carries its wire id (spec p10/09 R14).
fn served(wire: &str) -> String {
    let prefix = kn_wire_id::Prefix::parse("ono").unwrap();
    kn_wire_id::decode_as(prefix, wire).unwrap().to_string()
}

fn frozen_conflict(error: &WriteError) -> Option<String> {
    match error {
        WriteError::Conflict { code, meta, .. } if *code == lifecycle::ORG_NODE_OFFBOARDING => {
            meta.get("offboarding").and_then(Value::as_str).map(served)
        }
        WriteError::ConflictAt(at) if at.code == lifecycle::ORG_NODE_OFFBOARDING => {
            at.meta.get("offboarding").and_then(Value::as_str).map(served)
        }
        other => panic!("not a freeze: {other:?}"),
    }
}

/// R23: the root, then a frozen neighbour (ancestor, descendant or the node), then the status.
#[sqlx::test(migrations = false)]
async fn start_refuses_in_order(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    for t in f.tenants() {
        assert!(matches!(f.start(&t, t.root).await, Err(Refusal::Root)), "{:?}", t.mode);
        let frozen = f.frozen(&t).await;
        for node in [frozen.region, frozen.site] {
            match f.start(&t, node).await {
                Err(Refusal::Frozen { offboarding }) => assert_eq!(offboarding, frozen.offboarding),
                other => panic!("{other:?}"),
            }
        }
        match f.start(&t, frozen.other).await {
            Err(Refusal::NotSuspended { status }) => assert_eq!(status, "ACTIVE"),
            other => panic!("{other:?}"),
        }
        assert!(matches!(f.start(&t, Uuid::now_v7()).await, Err(Refusal::NotFound)));
        assert_eq!(f.offboarding_status(&t, frozen.offboarding).await, status::EXPORTING);
    }
}

/// R24, R26: a frozen subtree stays effectively suspended, and refuses every node write for the
/// root; the node beside it and the other tenant are untouched.
#[sqlx::test(migrations = false)]
async fn frozen_subtree_stays_effectively_suspended(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let t = f.a.clone();
    let frozen = f.frozen(&t).await;
    let mut tx = f.begin(&t).await;
    for (node, suspended) in [(frozen.region, true), (frozen.site, true), (frozen.other, false)] {
        assert_eq!(
            core_org_tree::effectively_suspended(&mut tx, node).await.unwrap(),
            suspended
        );
    }
    tx.rollback().await.unwrap();
    let id = frozen.offboarding.to_string();
    // A rename, a status change, a child, a move under it and a move of it.
    let refused = [
        f.update(&t, NODES, frozen.site, json!({"name": "Bergen"}))
            .await
            .unwrap_err(),
        f.update(&t, NODES, frozen.region, json!({"status": "ACTIVE"}))
            .await
            .unwrap_err(),
        f.create(
            &t,
            NODES,
            json!({"name": "Ops", "nodeType": "team", "parent": frozen.site.to_string()}),
        )
        .await
        .unwrap_err(),
        f.update(&t, NODES, frozen.region, json!({"parent": frozen.other.to_string()}))
            .await
            .unwrap_err(),
        f.delete(&t, NODES, frozen.site).await.unwrap_err(),
    ];
    for error in &refused {
        assert_eq!(frozen_conflict(error).as_deref(), Some(id.as_str()), "{error:?}");
    }
    // The status change names its member (R26's pointer).
    assert!(
        matches!(&refused[1], WriteError::ConflictAt(at) if at.pointer == "/data/attributes/status"),
        "{:?}",
        refused[1]
    );
    // Beside the subtree and in the other tenant, nothing is frozen.
    f.update(&t, NODES, frozen.other, json!({"name": "Sud"})).await.unwrap();
    f.types(&f.b).await;
    let foreign = f.node(&f.b, "North", "region", f.b.root).await;
    f.update(&f.b, NODES, foreign, json!({"status": "SUSPENDED"}))
        .await
        .unwrap();
    f.update(&f.b, NODES, foreign, json!({"name": "Nord"})).await.unwrap();
    f.node(&f.b, "Oslo", "site", foreign).await;
    // N's status stays SUSPENDED.
    assert_eq!(f.node_row(&t, frozen.region).await["status"], json!("SUSPENDED"));
}

/// R27: the trigger fires inside the writing statement, for a writer that skips the pipeline, and
/// names the offboarding.
#[sqlx::test(migrations = false)]
async fn trigger_fires_inside_the_statement(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    for t in f.tenants() {
        let frozen = f.frozen(&t).await;
        let mut tx = f.begin(&t).await;
        let error = sqlx::query("UPDATE org_node SET name = 'x' WHERE tenant_id = $1 AND id = $2")
            .bind(t.scope.id().as_uuid())
            .bind(frozen.site)
            .execute(tx.conn())
            .await
            .unwrap_err();
        assert_eq!(kn_db::frozen_by(&error), Some(frozen.offboarding.to_string()));
        match kn_db::DbError::from(error) {
            kn_db::DbError::OrgNodeOffboarding { offboarding } => {
                assert_eq!(offboarding, frozen.offboarding.to_string());
            }
            other => panic!("{other:?}"),
        }
        tx.rollback().await.unwrap();
        // A setting value at the frozen node, written straight in SQL.
        let mut tx = f.begin(&t).await;
        let error = sqlx::query(
            "INSERT INTO setting_value (id, tenant_id, scope, org_node_id, key, value) \
             VALUES (gen_random_uuid(), $1, 'org-node', $2, 'ui.brand.name', '\"x\"')",
        )
        .bind(t.scope.id().as_uuid())
        .bind(frozen.site)
        .execute(tx.conn())
        .await
        .unwrap_err();
        assert_eq!(
            kn_db::frozen_by(&error),
            Some(frozen.offboarding.to_string()),
            "{error}"
        );
        tx.rollback().await.unwrap();
    }
}

/// R27, R43: a delete passes only while the freezing offboarding is `PURGING`.
#[sqlx::test(migrations = false)]
async fn delete_passes_only_while_purging(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let t = f.a.clone();
    let frozen = f.frozen(&t).await;
    let id = frozen.offboarding.to_string();
    assert_eq!(
        frozen_conflict(&f.delete(&t, NODES, frozen.site).await.unwrap_err()).as_deref(),
        Some(id.as_str())
    );
    f.set_offboarding_status(&t, frozen.offboarding, status::PURGING).await;
    f.delete(&t, NODES, frozen.site).await.unwrap();
    // An update is still refused while purging.
    assert_eq!(
        frozen_conflict(
            &f.update(&t, NODES, frozen.region, json!({"name": "x"}))
                .await
                .unwrap_err()
        )
        .as_deref(),
        Some(id.as_str())
    );
}

/// R24, R28: a cancel unfreezes the subtree, changes nothing else of the node (no status, so no
/// cutoff), and the subtree takes writes again.
#[sqlx::test(migrations = false)]
async fn cancel_stamps_no_cutoff(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    for t in f.tenants() {
        let frozen = f.frozen(&t).await;
        let before = f.node_row(&t, frozen.region).await;
        let cancelled = f.cancel(&t, frozen.offboarding).await.unwrap();
        assert_eq!(cancelled.node, frozen.region);
        assert_eq!(cancelled.from, status::EXPORTING);
        let after = f.node_row(&t, frozen.region).await;
        assert_eq!(after["offboarding_id"], Value::Null);
        let strip = |mut row: Value| {
            let row = row.as_object_mut().unwrap();
            row.remove("offboarding_id");
            row.remove("updated_at");
            row.remove("updated_by");
            Value::Object(row.clone())
        };
        assert_eq!(strip(before), strip(after), "{:?}", t.mode);
        assert_eq!(f.offboarding_status(&t, frozen.offboarding).await, status::CANCELLED);
        f.update(&t, NODES, frozen.site, json!({"name": "Bergen"}))
            .await
            .unwrap();
        // Cancelled is final.
        assert!(matches!(
            f.cancel(&t, frozen.offboarding).await,
            Err(Refusal::Transition { .. })
        ));
    }
}

/// R28: from `PURGING`, `PURGE_BLOCKED` or `PURGED` a cancel is `INVALID_STATUS_TRANSITION`, and
/// the subtree stays frozen.
#[sqlx::test(migrations = false)]
async fn purging_cannot_be_cancelled(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let t = f.a.clone();
    let frozen = f.frozen(&t).await;
    for to in [status::PURGING, status::PURGE_BLOCKED, status::PURGED] {
        f.set_offboarding_status(&t, frozen.offboarding, to).await;
        match f.cancel(&t, frozen.offboarding).await {
            Err(Refusal::Transition { from, to: asked }) => {
                assert_eq!(from, to);
                assert_eq!(asked, status::CANCELLED);
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(
            f.node_row(&t, frozen.region).await["offboarding_id"],
            json!(frozen.offboarding.to_string())
        );
    }
}

/// R57: each step is one conditional update; a second step from the same status finds nothing.
#[sqlx::test(migrations = false)]
async fn transitions_are_compare_and_set(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let t = f.a.clone();
    let frozen = f.frozen(&t).await;
    let mut tx = f.begin(&t).await;
    assert!(
        lifecycle::transition(&mut tx, frozen.offboarding, status::EXPORTING, status::EXPORTED)
            .await
            .unwrap()
    );
    assert!(
        !lifecycle::transition(&mut tx, frozen.offboarding, status::EXPORTING, status::EXPORTED)
            .await
            .unwrap()
    );
    tx.commit().await.unwrap();
    assert_eq!(f.offboarding_status(&t, frozen.offboarding).await, status::EXPORTED);
}

/// R57: an export that ends after a cancel finds the row `CANCELLED` and loses.
#[sqlx::test(migrations = false)]
async fn exported_over_cancelled_loses(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let t = f.a.clone();
    let frozen = f.frozen(&t).await;
    f.cancel(&t, frozen.offboarding).await.unwrap();
    let mut tx = f.begin(&t).await;
    assert!(
        !lifecycle::transition(&mut tx, frozen.offboarding, status::EXPORTING, status::EXPORTED)
            .await
            .unwrap()
    );
    tx.rollback().await.unwrap();
    assert_eq!(f.offboarding_status(&t, frozen.offboarding).await, status::CANCELLED);
}

/// R28, R57: a cancel waits for an export page that holds the row, then deletes its part too.
#[sqlx::test(migrations = false)]
async fn cancel_waits_for_an_export_page_and_deletes_its_part(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let t = f.a.clone();
    let frozen = f.frozen(&t).await;
    // The page: the row locked, a part written, not yet committed.
    let mut page = f.begin(&t).await;
    sqlx::query("SELECT 1 FROM org_node_offboarding WHERE tenant_id = $1 AND id = $2 FOR UPDATE")
        .bind(t.scope.id().as_uuid())
        .bind(frozen.offboarding)
        .execute(page.conn())
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO org_node_export_part (tenant_id, offboarding_id, n, name, kind, media_type, bytes, sha256, rows) \
         VALUES ($1, $2, 1, 'nodes.ndjson.gz', 'ndjson', 'application/gzip', '\\x00', repeat('0', 64), 1)",
    )
    .bind(t.scope.id().as_uuid())
    .bind(frozen.offboarding)
    .execute(page.conn())
    .await
    .unwrap();
    let cancel = {
        let (db, scope, id) = (f.db.clone(), t.scope.clone(), frozen.offboarding);
        tokio::spawn(async move {
            let mut tx = db.begin_tenant(&scope, kn_db::NodeBinding::root("test")).await.unwrap();
            let cancelled = lifecycle::cancel(&mut tx, id, Duration::from_secs(10)).await;
            tx.commit().await.unwrap();
            cancelled.map(|c| c.from)
        })
    };
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!cancel.is_finished(), "the cancel waits for the page");
    page.commit().await.unwrap();
    assert_eq!(cancel.await.unwrap().unwrap(), status::EXPORTING);
    let mut admin = f.tdb.admin().await;
    let parts: i64 = sqlx::query_scalar("SELECT count(*) FROM org_node_export_part WHERE tenant_id = $1")
        .bind(t.scope.id().as_uuid())
        .fetch_one(&mut admin)
        .await
        .unwrap();
    assert_eq!(parts, 0);
}

/// R24: the probe of a tenant with nothing frozen is the partial index.
#[sqlx::test(migrations = false)]
async fn partial_index_probe_when_nothing_is_frozen(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let mut admin = f.tdb.admin().await;
    let definition: String =
        sqlx::query_scalar("SELECT indexdef FROM pg_indexes WHERE indexname = 'ix_org_node_offboarding'")
            .fetch_one(&mut admin)
            .await
            .unwrap();
    assert!(definition.contains("(tenant_id)"), "{definition}");
    assert!(
        definition.contains("WHERE (offboarding_id IS NOT NULL)"),
        "{definition}"
    );
    // Nothing frozen: a node write passes the trigger's first probe.
    drop(admin);
    f.types(&f.a).await;
    let region = f.node(&f.a, "North", "region", f.a.root).await;
    f.update(&f.a, NODES, region, json!({"name": "Nord"})).await.unwrap();
}

/// R27: every table with an `org_node_id` column is in `FROZEN` (and has the trigger) or in
/// `UNFROZEN` with its reason; every user collection table has the trigger.
#[sqlx::test(migrations = false)]
async fn freeze_trigger_covers_node_tables(pool: PgPoolOptions, connect: PgConnectOptions) {
    let f = Fixture::new(pool, connect).await;
    let mut admin = f.tdb.admin().await;
    let tables: Vec<(String, String, bool)> = sqlx::query_as(
        "SELECT c.table_schema, c.table_name, EXISTS (SELECT 1 FROM pg_trigger g \
             JOIN pg_class r ON r.oid = g.tgrelid JOIN pg_namespace s ON s.oid = r.relnamespace \
             WHERE s.nspname = c.table_schema AND r.relname = c.table_name \
               AND g.tgname = 'kn_org_node_frozen' AND NOT g.tgisinternal) \
         FROM information_schema.columns c \
         JOIN information_schema.tables t ON t.table_schema = c.table_schema AND t.table_name = c.table_name \
         WHERE c.column_name = 'org_node_id' AND t.table_type = 'BASE TABLE' \
         ORDER BY 1, 2",
    )
    .fetch_all(&mut admin)
    .await
    .unwrap();
    let unfrozen: BTreeSet<&str> = lifecycle::UNFROZEN.iter().map(|(t, _)| *t).collect();
    let mut problems = Vec::new();
    for (schema, table, triggered) in &tables {
        let name = if schema == "public" {
            table.clone()
        } else {
            format!("{schema}.{table}")
        };
        if schema.starts_with("t_") {
            if !triggered {
                problems.push(format!("{name}: a user table without the trigger"));
            }
        } else if lifecycle::FROZEN.contains(&name.as_str()) {
            if !triggered {
                problems.push(format!("{name}: in FROZEN without the trigger"));
            }
        } else if !unfrozen.contains(name.as_str()) {
            problems.push(format!("{name}: in neither FROZEN nor UNFROZEN"));
        }
    }
    // `org_node` is the node: its trigger reads its own id and parent.
    for name in lifecycle::FROZEN.into_iter().filter(|name| *name != "org_node") {
        if !tables
            .iter()
            .any(|(schema, table, _)| schema == "public" && table == name)
        {
            problems.push(format!("{name}: in FROZEN but has no org_node_id"));
        }
    }
    let node_trigger: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM pg_trigger WHERE tgrelid = 'public.org_node'::regclass \
         AND tgname = 'kn_org_node_frozen')",
    )
    .fetch_one(&mut admin)
    .await
    .unwrap();
    if !node_trigger {
        problems.push("org_node: in FROZEN without the trigger".to_owned());
    }
    assert!(problems.is_empty(), "{problems:#?}");
}
