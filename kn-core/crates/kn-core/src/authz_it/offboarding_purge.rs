//! Kn-dev spec p9/12 R39–R53, R57, R58: an offboarding's confirm and purge on the core process as
//! `serve` wires it, through its own job workers. The purge erases the subtree and nothing else:
//! every row outside it, and every row of the other tenant, is fingerprinted before and compared
//! after. It never runs without the requester's confirmed export.

use super::apply_prereqs::pat;
use super::node_admin::Tree;
use super::*;

const OFFBOARDINGS: &str = "org-node-offboardings";
const CASES: &str = "cases";
const NOTES: &str = "notes";
/// The grace period off, so a confirmed purge runs at once.
const NO_DELAY: (&str, &str) = ("org-tree.offboarding.purge-delay-hours", "0");

fn patch(id: Uuid, attributes: Value) -> Value {
    json!({"data": {"type": OFFBOARDINGS, "id": id, "attributes": attributes}})
}

impl Harness {
    /// `cases` (a title) and `notes` (a title and a lookup to `cases`) in tenant `t`.
    pub(super) async fn purge_collections(&self, t: &T) {
        let cases = json!([{"name": "title", "type": "STRING"}]);
        let (status, body) = self
            .call(
                Method::POST,
                &definitions_path(t, None),
                t,
                Some(t.admin),
                Some(definition(CASES, cases)),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let notes = json!([{"name": "title", "type": "STRING"},
            {"name": "case", "type": "LOOKUP", "reference": {"collection": CASES}}]);
        let (status, body) = self
            .call(
                Method::POST,
                &definitions_path(t, None),
                t,
                Some(t.admin),
                Some(definition(NOTES, notes)),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }

    /// A record of `collection` at `node` in `t`, with `case` when given.
    pub(super) async fn placed(&self, t: &T, collection: &str, node: Uuid, title: &str, case: Option<Uuid>) -> Uuid {
        let mut relationships = json!({"orgNode": {"data": {"type": "org-nodes", "id": node}}});
        if let Some(case) = case {
            relationships["case"] = json!({"data": {"type": CASES, "id": case}});
        }
        let body = json!({"data": {"type": collection, "attributes": {"title": title},
            "relationships": relationships}});
        let (status, answer) = self
            .call(Method::POST, &api_path(t, collection), t, Some(t.admin), Some(body))
            .await;
        assert_eq!(status, StatusCode::CREATED, "{answer}");
        crate::testing::parse_any(answer["data"]["id"].as_str().unwrap()).unwrap()
    }

    /// The manifest's digest, fetched as the requester.
    async fn digest(&self, id: Uuid) -> String {
        let file = self
            .export_call(Method::GET, &self.export_path(id, "/manifest"), self.b.admin, None)
            .await;
        assert_eq!(file.status, StatusCode::OK);
        crate::org_lifecycle::export::sha256(&file.bytes)
    }

    /// `PATCH` offboarding `id` as `user` in a signed-in session.
    async fn offboarding_patch(&self, id: Uuid, user: Uuid, attributes: Value) -> (StatusCode, Value) {
        self.call(
            Method::PATCH,
            &api_path(&self.b, &format!("{OFFBOARDINGS}/{id}")),
            &self.b,
            Some(user),
            Some(patch(id, attributes)),
        )
        .await
    }

    /// Confirms `id`'s purge with its manifest's digest as the requester.
    async fn confirm(&self, id: Uuid) -> (StatusCode, Value) {
        let digest = self.digest(id).await;
        self.offboarding_patch(
            id,
            self.b.admin,
            json!({"status": "PURGE_SCHEDULED", "confirmExportSha256": digest}),
        )
        .await
    }

    /// Waits until the tenant has no purge job left, so every one enqueued has run to its end: what
    /// a purge that must not run leaves behind is then read at once, not after a timeout.
    async fn purge_jobs_end(&self) {
        for _ in 0..1_200 {
            let mut admin = self.tdb.admin().await;
            let left: i64 = sqlx::query_scalar(
                "SELECT count(*) FROM job_queue WHERE tenant_id = $1 AND kind = 'core.org-node.purge'",
            )
            .bind(self.b.uuid())
            .fetch_one(&mut admin)
            .await
            .unwrap();
            if left == 0 {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("a purge job never ended");
    }

    /// The offboarding's status once it is `status` or after 30 s: what it is then.
    async fn status_becomes(&self, id: Uuid, status: &str) -> String {
        let mut now = String::new();
        for _ in 0..600 {
            let mut admin = self.tdb.admin().await;
            now = sqlx::query_scalar("SELECT status FROM org_node_offboarding WHERE tenant_id = $1 AND id = $2")
                .bind(self.b.uuid())
                .bind(id)
                .fetch_one(&mut admin)
                .await
                .unwrap();
            if now == status {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        if now != status {
            let mut admin = self.tdb.admin().await;
            let row: Value = sqlx::query_scalar(
                "SELECT jsonb_build_object('phase', phase, 'cursor', cursor, 'counts', counts, \
                 'jobs', (SELECT jsonb_agg(jsonb_build_object('attempts', attempts, 'error', last_error)) \
                   FROM job_queue WHERE tenant_id = $1 AND kind = 'core.org-node.purge'), \
                 'dead', (SELECT jsonb_agg(to_jsonb(d) - 'payload') FROM job_queue_dead d \
                   WHERE tenant_id = $1 AND kind = 'core.org-node.purge')) \
                 FROM org_node_offboarding WHERE tenant_id = $1 AND id = $2",
            )
            .bind(self.b.uuid())
            .bind(id)
            .fetch_one(&mut admin)
            .await
            .unwrap();
            eprintln!("offboarding {id} is {now}, not {status}: {row}");
        }
        now
    }

    /// The user tables of `collection` (every tenant's rows, one per schema).
    async fn tables_of(&self, collection: &str) -> Vec<String> {
        let mut admin = self.tdb.admin().await;
        sqlx::query_scalar(
            "SELECT format('%I.%I', table_schema, table_name) FROM information_schema.columns \
             WHERE column_name = 'org_node_id' AND table_name LIKE '%' || $1 ORDER BY 1",
        )
        .bind(collection.replace('-', "_"))
        .fetch_all(&mut admin)
        .await
        .unwrap()
    }

    /// A fingerprint of tenant `tenant`'s rows that are not of `nodes` (nodes, closure rows,
    /// assignments, values, tokens, records), not of `users`, and not versions of `records`.
    async fn fingerprint(
        &self,
        tenant: Uuid,
        nodes: &[Uuid],
        users: &[Uuid],
        records: &[Uuid],
    ) -> Vec<(String, String)> {
        let mut tables: Vec<(String, String)> = vec![
            ("org_node".into(), "NOT (x.id = ANY($2))".into()),
            ("org_node_closure".into(), "NOT (x.descendant_id = ANY($2))".into()),
            (
                "org_assignment".into(),
                "NOT (x.org_node_id = ANY($2)) AND NOT (x.user_id = ANY($3))".into(),
            ),
            (
                "setting_value".into(),
                "NOT (coalesce(x.org_node_id, x.tenant_id) = ANY($2))".into(),
            ),
            ("platform_user".into(), "NOT (x.id = ANY($3))".into()),
            (
                "personal_access_token".into(),
                "NOT (coalesce(x.org_node_id, x.tenant_id) = ANY($2))".into(),
            ),
            ("data_record_version".into(), "NOT (x.record_id = ANY($4))".into()),
            ("org_node_template".into(), "true".into()),
            ("custom_host".into(), "true".into()),
            ("document".into(), "NOT (x.org_node_id = ANY($2))".into()),
        ];
        for collection in [CASES, NOTES] {
            for table in self.tables_of(collection).await {
                tables.push((table, "NOT (x.org_node_id = ANY($2))".into()));
            }
        }
        let mut admin = self.tdb.admin().await;
        let mut found = Vec::new();
        for (table, condition) in tables {
            let sql = format!(
                "SELECT count(*)::text || ':' || md5(coalesce(string_agg(x::text, '|' ORDER BY x::text), '')) \
                 FROM {table} x WHERE x.tenant_id = $1 AND {condition}"
            );
            let hash: String = sqlx::QueryBuilder::<sqlx::Postgres>::new(sql)
                .build_query_scalar()
                .bind(tenant)
                .bind(nodes)
                .bind(users)
                .bind(records)
                .fetch_one(&mut admin)
                .await
                .unwrap();
            found.push((table, hash));
        }
        found
    }

    async fn scalar_i64(&self, sql: &'static str, a: Uuid, b: Uuid) -> i64 {
        let mut admin = self.tdb.admin().await;
        sqlx::query_scalar(sql)
            .bind(a)
            .bind(b)
            .fetch_one(&mut admin)
            .await
            .unwrap()
    }
}

/// What a purge test sets up in tenant `b` (and the same shapes in `a`).
struct World {
    tree: Tree,
    /// Records at `north` and `north_1` (in S).
    inside: Vec<Uuid>,
    /// Records at `south` and at the root.
    outside: Vec<Uuid>,
    /// A record deleted at `north_1` before the offboarding.
    deleted: Uuid,
    /// A user whose only assignment is at `north_1`.
    owned: Uuid,
}

async fn world(h: &Harness) -> World {
    let tree = Tree::new(h).await;
    h.purge_collections(&h.b).await;
    h.purge_collections(&h.a).await;
    let t = &h.b;
    let n = h.placed(t, CASES, tree.north, "n", None).await;
    let n1 = h.placed(t, CASES, tree.north_1, "n1", None).await;
    // A note in S naming a case in S blocks nothing: both go. (A reference reaches down only:
    // every node that reads the note reads the case.)
    let inner = h.placed(t, NOTES, tree.north, "inner", Some(n1)).await;
    let s = h.placed(t, CASES, tree.south, "s", None).await;
    let r = h.placed(t, CASES, t.uuid(), "r", None).await;
    let rs = h.placed(t, NOTES, tree.south, "rs", Some(s)).await;
    let deleted = h.placed(t, CASES, tree.north_1, "gone", None).await;
    let (status, body) = h.delete(t, t.admin, CASES, &deleted.to_string()).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    // Tenant a: the same shapes at its root.
    let a = &h.a;
    let ac = h.placed(a, CASES, a.uuid(), "a", None).await;
    h.placed(a, NOTES, a.uuid(), "an", Some(ac)).await;
    // A user whose only assignment is in S.
    let owned = h.user(t, "owned@tenant-b.example.com", "Member").await;
    let profile = h.profile(t, "Member").await;
    let (status, body) = h.assign(t, t.admin, owned, tree.north_1, profile).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let mut admin = h.tdb.admin().await;
    sqlx::query("DELETE FROM org_assignment WHERE tenant_id = $1 AND user_id = $2 AND org_node_id = $1")
        .bind(t.uuid())
        .bind(owned)
        .execute(&mut admin)
        .await
        .unwrap();
    World {
        tree,
        inside: vec![n, n1, inner],
        outside: vec![s, r, rs],
        deleted,
        owned,
    }
}

/// R40–R53: a confirmed purge erases S's records, their history and the history of a record
/// deleted there before, S's assignments, the account only S held, and S's nodes, leaving a
/// tombstone per node; every row outside S and every row of tenant `a` is unchanged.
#[sqlx::test(migrations = false)]
async fn never_writes_outside_the_subtree(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::with_settings(pool, connect, &[NO_DELAY]).await;
    let w = world(&h).await;
    let nodes = vec![w.tree.north, w.tree.north_1];
    let shared = vec![w.tree.lead, w.tree.member, w.owned];
    let mut records = w.inside.clone();
    records.push(w.deleted);
    let before_b = h.fingerprint(h.b.uuid(), &nodes, &shared, &records).await;
    let before_a = h.fingerprint(h.a.uuid(), &[], &[], &[]).await;

    let id = h.offboard(w.tree.north).await;
    assert_eq!(h.exported(id).await.0, "EXPORTED");
    let (status, body) = h.confirm(id).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["attributes"]["status"], json!("PURGE_SCHEDULED"), "{body}");
    assert!(body["data"]["attributes"]["notBefore"].is_string(), "{body}");
    assert_eq!(h.status_becomes(id, "PURGED").await, "PURGED");

    // Nothing outside S changed, in either tenant.
    assert_eq!(h.fingerprint(h.b.uuid(), &nodes, &shared, &records).await, before_b);
    assert_eq!(h.fingerprint(h.a.uuid(), &[], &[], &[]).await, before_a);

    // S is gone: records, their history, the deleted record's history, nodes and closure rows.
    for (collection, record) in [(CASES, w.inside[0]), (CASES, w.inside[1]), (NOTES, w.inside[2])] {
        let (status, _) = h
            .call(
                Method::GET,
                &api_path(&h.b, &format!("{collection}/{record}")),
                &h.b,
                Some(h.b.admin),
                None,
            )
            .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }
    let mut admin = h.tdb.admin().await;
    let versions: i64 =
        sqlx::query_scalar("SELECT count(*) FROM data_record_version WHERE tenant_id = $1 AND record_id = ANY($2)")
            .bind(h.b.uuid())
            .bind(&records)
            .fetch_one(&mut admin)
            .await
            .unwrap();
    assert_eq!(
        versions, 0,
        "R43, R44: no version of a purged or earlier deleted record"
    );
    let left: i64 = sqlx::query_scalar(
        "SELECT (SELECT count(*) FROM org_node WHERE tenant_id = $1 AND id = ANY($2)) \
              + (SELECT count(*) FROM org_node_closure WHERE tenant_id = $1 AND descendant_id = ANY($2)) \
              + (SELECT count(*) FROM org_assignment WHERE tenant_id = $1 AND org_node_id = ANY($2))",
    )
    .bind(h.b.uuid())
    .bind(&nodes)
    .fetch_one(&mut admin)
    .await
    .unwrap();
    assert_eq!(left, 0);
    // R36: the ledger names exactly the purged records.
    let ledger: Vec<Uuid> = sqlx::query_scalar(
        "SELECT record_id FROM org_node_purged_record WHERE tenant_id = $1 AND offboarding_id = $2 ORDER BY record_id",
    )
    .bind(h.b.uuid())
    .bind(id)
    .fetch_all(&mut admin)
    .await
    .unwrap();
    let mut expected = w.inside.clone();
    expected.sort();
    assert_eq!(ledger, expected);
    // R53: one tombstone per node, its externalKey kept and no name.
    let tombstones: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM org_node_tombstone WHERE tenant_id = $1 AND offboarding_id = $2 AND id = ANY($3)",
    )
    .bind(h.b.uuid())
    .bind(id)
    .bind(&nodes)
    .fetch_one(&mut admin)
    .await
    .unwrap();
    assert_eq!(tombstones, 2);
    // R49: the owned user is anonymized; the others keep their root assignment and account.
    let users: Vec<(Uuid, String, Option<String>)> =
        sqlx::query_as("SELECT id, status, email FROM platform_user WHERE tenant_id = $1 AND id = ANY($2) ORDER BY id")
            .bind(h.b.uuid())
            .bind(&shared)
            .fetch_all(&mut admin)
            .await
            .unwrap();
    for (user, status, email) in users {
        if user == w.owned {
            assert_eq!((status.as_str(), email), ("ANONYMIZED", None));
        } else {
            assert_ne!(status, "ANONYMIZED");
            assert!(email.is_some());
        }
    }
    let (counts, expires): (Value, bool) = sqlx::query_as(
        "SELECT counts, export_expires_at IS NOT NULL FROM org_node_offboarding WHERE tenant_id = $1 AND id = $2",
    )
    .bind(h.b.uuid())
    .bind(id)
    .fetch_one(&mut admin)
    .await
    .unwrap();
    drop(admin);
    assert!(expires);
    assert_eq!(counts["purgedNodes"], json!(2), "{counts}");
    assert_eq!(counts["purgedRecords"], json!(3), "{counts}");
    assert_eq!(counts["anonymizedUsers"], json!(1), "{counts}");
    let purged = h.events("org-node.purged").await;
    assert_eq!(purged.len(), 1);
    assert_eq!(purged[0].details["nodes"], json!(2));
    assert_eq!(h.events("user.anonymized").await.len(), 1);
    // The manifest stays the requester's after the purge (R36), and the outside is intact.
    let file = h
        .export_call(Method::GET, &h.export_path(id, "/manifest"), h.b.admin, None)
        .await;
    assert_eq!(file.status, StatusCode::OK);
    for record in w.outside {
        let found = h
            .scalar_i64(
                "SELECT count(*) FROM org_node_purged_record WHERE tenant_id = $1 AND record_id = $2",
                h.b.uuid(),
                record,
            )
            .await;
        assert_eq!(found, 0);
    }
}

/// R39, R40: a purge job runs only for a confirmed export whose manifest exists. Enqueued by hand
/// for an unconfirmed, a cancelled or an erased export, it ends and erases nothing.
#[sqlx::test(migrations = false)]
async fn never_runs_without_a_confirmed_export(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::with_settings(pool, connect, &[NO_DELAY]).await;
    let w = world(&h).await;
    let scope = h.scope(&h.b).await;
    let enqueue = |id: Uuid| {
        let h = &h;
        let scope = scope.clone();
        async move {
            let mut tx =
                h.db.begin_tenant(&scope, kn_db::NodeBinding::root("test"))
                    .await
                    .unwrap();
            crate::org_lifecycle::purge::enqueue(&mut tx, id, Duration::ZERO)
                .await
                .unwrap();
            tx.commit().await.unwrap();
        }
    };
    let id = h.offboard(w.tree.north).await;
    assert_eq!(h.exported(id).await.0, "EXPORTED");

    // A wrong digest confirms nothing.
    let (status, body) = h
        .offboarding_patch(
            id,
            h.b.admin,
            json!({"status": "PURGE_SCHEDULED", "confirmExportSha256": "0".repeat(64)}),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["errors"][0]["code"], json!("exportNotConfirmed"), "{body}");
    assert_eq!(
        body["errors"][0]["source"]["pointer"],
        json!("/data/attributes/confirmExportSha256")
    );

    // Unconfirmed, even if a row says PURGE_SCHEDULED and is due.
    let mut admin = h.tdb.admin().await;
    sqlx::query(
        "UPDATE org_node_offboarding SET status = 'PURGE_SCHEDULED', not_before = now() - interval '1 hour' \
         WHERE tenant_id = $1 AND id = $2",
    )
    .bind(h.b.uuid())
    .bind(id)
    .execute(&mut admin)
    .await
    .unwrap();
    drop(admin);
    enqueue(id).await;
    h.purge_jobs_end().await;
    assert_eq!(h.status_becomes(id, "PURGE_SCHEDULED").await, "PURGE_SCHEDULED");
    let nodes = h
        .scalar_i64(
            "SELECT count(*) FROM org_node WHERE tenant_id = $1 AND id = $2",
            h.b.uuid(),
            w.tree.north,
        )
        .await;
    assert_eq!(nodes, 1, "an unconfirmed purge erased the node");

    // Cancelled: the job ends.
    let mut admin = h.tdb.admin().await;
    sqlx::query(
        "UPDATE org_node_offboarding SET status = 'EXPORTED', not_before = NULL WHERE tenant_id = $1 AND id = $2",
    )
    .bind(h.b.uuid())
    .bind(id)
    .execute(&mut admin)
    .await
    .unwrap();
    drop(admin);
    let (status, body) = h.offboarding_patch(id, h.b.admin, json!({"status": "CANCELLED"})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    enqueue(id).await;
    h.purge_jobs_end().await;
    assert_eq!(h.status_becomes(id, "CANCELLED").await, "CANCELLED");
    // R57: a confirm after the cancel is an invalid transition.
    let (status, body) = h
        .offboarding_patch(
            id,
            h.b.admin,
            json!({"status": "PURGE_SCHEDULED", "confirmExportSha256": "0".repeat(64)}),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["errors"][0]["code"], json!("INVALID_STATUS_TRANSITION"), "{body}");
    for record in &w.inside {
        let (status, _) = h
            .call(
                Method::GET,
                &api_path(&h.b, &format!("{CASES}/{record}")),
                &h.b,
                Some(h.b.admin),
                None,
            )
            .await;
        // The note is not a case: only the cases are read here.
        assert!(matches!(status, StatusCode::OK | StatusCode::NOT_FOUND));
    }
    let kept = h
        .scalar_i64(
            "SELECT count(*) FROM org_node_purged_record WHERE tenant_id = $1 AND offboarding_id = $2",
            h.b.uuid(),
            id,
        )
        .await;
    assert_eq!(kept, 0);
}

/// R39, R58: only the requester confirms, in a signed-in session; a reference from outside
/// blocks the confirm until it is removed; the grace period is fixed on the row.
#[sqlx::test(migrations = false)]
async fn the_confirm_is_the_requesters_and_blockers_refuse_it(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let w = world(&h).await;
    // From the root, the one place outside S that may name a record in S.
    let outside = h.placed(&h.b, NOTES, h.b.uuid(), "ref", Some(w.inside[1])).await;
    let second = h
        .user(&h.b, "second-admin@tenant-b.example.com", "System Administrator")
        .await;
    let id = h.offboard(w.tree.north).await;
    assert_eq!(h.exported(id).await.0, "EXPORTED");
    let digest = h.digest(id).await;
    let confirm = json!({"status": "PURGE_SCHEDULED", "confirmExportSha256": digest});

    let (status, body) = h.offboarding_patch(id, second, confirm.clone()).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["errors"][0]["meta"]["reason"], json!("requester"), "{body}");

    let path = api_path(&h.b, &format!("{OFFBOARDINGS}/{id}"));
    let (status, body) = pat(
        &h,
        Method::PATCH,
        &path,
        &h.b,
        h.b.admin,
        Some(patch(id, confirm.clone())),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["errors"][0]["code"], json!("OFFBOARDING_NEEDS_SESSION"), "{body}");

    let (status, body) = h.offboarding_patch(id, h.b.admin, confirm.clone()).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["errors"][0]["code"], json!("ORG_NODE_PURGE_BLOCKED"), "{body}");
    let blockers = body["errors"][0]["meta"]["blockers"].as_array().unwrap();
    assert!(
        blockers
            .iter()
            .any(|b| b["kind"] == json!("reference") && b["collection"] == json!(NOTES) && b["count"] == json!(1)),
        "{body}"
    );

    // Clearing the reference (allowed under the freeze) lets the confirm pass.
    let clear = json!({"data": {"type": NOTES, "id": outside,
        "relationships": {"case": {"data": null}}}});
    let (status, body) = h
        .call(
            Method::PATCH,
            &api_path(&h.b, &format!("{NOTES}/{outside}")),
            &h.b,
            Some(h.b.admin),
            Some(clear),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = h.offboarding_patch(id, h.b.admin, confirm).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    // The default grace period (24 h) holds the purge; a cancel still stops it.
    let mut admin = h.tdb.admin().await;
    let (hours, confirmed_by): (f64, Option<Uuid>) = sqlx::query_as(
        "SELECT extract(epoch FROM (not_before - confirmed_at))::float8 / 3600, confirmed_by \
         FROM org_node_offboarding WHERE tenant_id = $1 AND id = $2",
    )
    .bind(h.b.uuid())
    .bind(id)
    .fetch_one(&mut admin)
    .await
    .unwrap();
    drop(admin);
    assert!((hours - 24.0).abs() < 0.01, "{hours}");
    assert_eq!(confirmed_by, Some(h.b.admin));
    assert_eq!(h.events("org-node.purge-scheduled").await.len(), 1);
    let (status, body) = h.offboarding_patch(id, h.b.admin, json!({"status": "CANCELLED"})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let left = h
        .scalar_i64(
            "SELECT count(*) FROM job_queue WHERE tenant_id = $1 AND kind = 'core.org-node.purge' \
             AND payload ->> 'offboardingId' = $2::text",
            h.b.uuid(),
            id,
        )
        .await;
    // The scheduled job may stay queued: it ends at once on a cancelled row.
    assert!(left <= 1);
}

/// R40, R45, R57: a reference that appears before the purge starts blocks it at the start, with
/// nothing erased; the requester resumes it in a session once the reference is gone; a cancel of
/// a purge that started is refused.
#[sqlx::test(migrations = false)]
async fn a_block_at_the_start_erases_nothing(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let w = world(&h).await;
    let id = h.offboard(w.tree.north).await;
    assert_eq!(h.exported(id).await.0, "EXPORTED");
    let (status, body) = h.confirm(id).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    // A reference from outside written past the freeze, as only a defect could.
    let mut admin = h.tdb.admin().await;
    // Tenant b's own table of notes: the one holding the note.
    let mut tables = Vec::new();
    for table in h.tables_of(NOTES).await {
        let sql = format!("SELECT count(*) FROM {table} WHERE tenant_id = $1 AND id = $2");
        let n: i64 = sqlx::QueryBuilder::<sqlx::Postgres>::new(sql)
            .build_query_scalar()
            .bind(h.b.uuid())
            .bind(w.outside[2])
            .fetch_one(&mut admin)
            .await
            .unwrap();
        if n == 1 {
            tables.push(table);
        }
    }
    assert_eq!(tables.len(), 1, "{tables:?}");
    let column: String = sqlx::query_scalar(
        "SELECT format('%I', column_name) FROM information_schema.columns WHERE format('%I.%I', table_schema, table_name) = $1 \
         AND column_name LIKE 'case%' LIMIT 1",
    )
    .bind(&tables[0])
    .fetch_one(&mut admin)
    .await
    .unwrap();
    let sql = format!(
        "UPDATE {} SET {column} = $3 WHERE tenant_id = $1 AND id = $2",
        tables[0]
    );
    sqlx::QueryBuilder::<sqlx::Postgres>::new(sql)
        .build()
        .bind(h.b.uuid())
        .bind(w.outside[2])
        .bind(w.inside[0])
        .execute(&mut admin)
        .await
        .unwrap();
    assert_eq!(h.status_becomes(id, "PURGE_SCHEDULED").await, "PURGE_SCHEDULED");
    // Due now.
    sqlx::query("UPDATE org_node_offboarding SET not_before = now() WHERE tenant_id = $1 AND id = $2")
        .bind(h.b.uuid())
        .bind(id)
        .execute(&mut admin)
        .await
        .unwrap();
    sqlx::query("UPDATE job_queue SET run_at = now() WHERE tenant_id = $1 AND kind = 'core.org-node.purge'")
        .bind(h.b.uuid())
        .execute(&mut admin)
        .await
        .unwrap();
    drop(admin);
    assert_eq!(h.status_becomes(id, "PURGE_BLOCKED").await, "PURGE_BLOCKED");
    let ledger = h
        .scalar_i64(
            "SELECT count(*) FROM org_node_purged_record WHERE tenant_id = $1 AND offboarding_id = $2",
            h.b.uuid(),
            id,
        )
        .await;
    assert_eq!(ledger, 0, "a block at the start erased nothing");
    assert_eq!(h.events("org-node.purge-blocked").await.len(), 1);
    // R28: a blocked purge is never cancelled.
    let (status, body) = h.offboarding_patch(id, h.b.admin, json!({"status": "CANCELLED"})).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");

    // R45, R58: a resume needs a session and the requester; still blocked, it blocks again.
    let path = api_path(&h.b, &format!("{OFFBOARDINGS}/{id}"));
    let resume = patch(id, json!({"status": "PURGING"}));
    let (status, body) = pat(&h, Method::PATCH, &path, &h.b, h.b.admin, Some(resume)).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["errors"][0]["code"], json!("OFFBOARDING_NEEDS_SESSION"), "{body}");
    let mut admin = h.tdb.admin().await;
    let sql = format!(
        "UPDATE {} SET {column} = NULL WHERE tenant_id = $1 AND id = $2",
        tables[0]
    );
    sqlx::QueryBuilder::<sqlx::Postgres>::new(sql)
        .build()
        .bind(h.b.uuid())
        .bind(w.outside[2])
        .execute(&mut admin)
        .await
        .unwrap();
    drop(admin);
    let (status, body) = h.offboarding_patch(id, h.b.admin, json!({"status": "PURGING"})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(h.status_becomes(id, "PURGED").await, "PURGED");
    let (status, _) = h
        .call(
            Method::GET,
            &api_path(&h.b, &format!("{NOTES}/{}", w.outside[2])),
            &h.b,
            Some(h.b.admin),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "the referencing record outside S stays");
}

/// R57: the purge's start and a cancel are compare-and-set: once `PURGING`, a cancel loses.
#[sqlx::test(migrations = false)]
async fn cancel_against_the_purge_start(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let tree = Tree::new(&h).await;
    let id = h.offboard(tree.north).await;
    assert_eq!(h.exported(id).await.0, "EXPORTED");
    let mut admin = h.tdb.admin().await;
    sqlx::query(
        "UPDATE org_node_offboarding SET status = 'PURGE_SCHEDULED', not_before = now() + interval '1 hour' \
         WHERE tenant_id = $1 AND id = $2",
    )
    .bind(h.b.uuid())
    .bind(id)
    .execute(&mut admin)
    .await
    .unwrap();
    drop(admin);
    let scope = h.scope(&h.b).await;
    let mut tx =
        h.db.begin_tenant(&scope, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
    assert!(
        core_org_tree::lifecycle::transition(&mut tx, id, "PURGE_SCHEDULED", "PURGING")
            .await
            .unwrap()
    );
    // The losing side of the race: the row is no longer PURGE_SCHEDULED.
    assert!(
        !core_org_tree::lifecycle::transition(&mut tx, id, "PURGE_SCHEDULED", "CANCELLED")
            .await
            .unwrap()
    );
    tx.commit().await.unwrap();
    let (status, body) = h.offboarding_patch(id, h.b.admin, json!({"status": "CANCELLED"})).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
}

/// R46: every table with an `org_node_id` column is purged, blocking or kept, and every table with
/// a typed record id is named.
#[sqlx::test(migrations = false)]
async fn purge_covers_every_node_table(pool: PgPoolOptions, connect: PgConnectOptions) {
    use core_org_tree::lifecycle::{BLOCKING, KEPT, PURGED, RECORD_IDS};
    let h = Harness::new(pool, connect).await;
    let mut admin = h.tdb.admin().await;
    let user_tables: Vec<String> = sqlx::query_scalar(
        "SELECT DISTINCT c.table_name::text FROM information_schema.columns c \
         WHERE c.table_schema = 'kn_data' AND c.column_name = 'org_node_id'",
    )
    .fetch_all(&mut admin)
    .await
    .unwrap();
    let named = |schema: &str, table: &str| {
        let full = if schema == "public" {
            table.to_owned()
        } else {
            format!("{schema}.{table}")
        };
        (full, table.to_owned())
    };
    let nodes: Vec<(String, String)> = sqlx::query_as(
        "SELECT table_schema::text, table_name::text FROM information_schema.columns \
         WHERE column_name = 'org_node_id' AND table_schema NOT IN ('pg_catalog', 'information_schema') \
         ORDER BY 1, 2",
    )
    .fetch_all(&mut admin)
    .await
    .unwrap();
    for (schema, table) in nodes {
        let (full, bare) = named(&schema, &table);
        if schema == "kn_data" && user_tables.contains(&bare) {
            continue; // a user collection's table: R43 pages it.
        }
        let listed = PURGED.iter().any(|(t, _)| *t == full)
            || BLOCKING.iter().any(|(t, _)| *t == full)
            || KEPT.iter().any(|(t, _)| *t == full);
        assert!(listed, "{full} has an org_node_id the purge does not classify (R46)");
    }
    let records: Vec<(String, String)> = sqlx::query_as(
        "SELECT table_schema::text, table_name::text FROM information_schema.columns \
         WHERE column_name = 'record_id' AND table_schema NOT IN ('pg_catalog', 'information_schema') \
         ORDER BY 1, 2",
    )
    .fetch_all(&mut admin)
    .await
    .unwrap();
    for (schema, table) in records {
        let (full, _) = named(&schema, &table);
        assert!(
            RECORD_IDS.iter().any(|(t, _)| *t == full),
            "{full} has a typed record id the purge does not name (R46)"
        );
    }
}

impl Harness {
    /// The row's `notBefore` minus its `confirmedAt`, in hours.
    async fn grace_hours(&self, id: Uuid) -> f64 {
        let mut admin = self.tdb.admin().await;
        sqlx::query_scalar(
            "SELECT (extract(epoch FROM not_before - confirmed_at) / 3600)::float8 \
             FROM org_node_offboarding WHERE tenant_id = $1 AND id = $2",
        )
        .bind(self.b.uuid())
        .bind(id)
        .fetch_one(&mut admin)
        .await
        .unwrap()
    }

    /// The purge jobs of `id` still queued, by their due time in seconds from now.
    async fn purge_jobs_due_in(&self, id: Uuid) -> Vec<f64> {
        let mut admin = self.tdb.admin().await;
        sqlx::query_scalar(
            "SELECT extract(epoch FROM run_at - now())::float8 FROM job_queue WHERE tenant_id = $1 \
             AND kind = 'core.org-node.purge' AND payload ->> 'offboardingId' = $2 ORDER BY run_at",
        )
        .bind(self.b.uuid())
        .bind(id.to_string())
        .fetch_all(&mut admin)
        .await
        .unwrap()
    }

    /// The offboarding's phase, polled until it is `phase` or 30 s pass.
    async fn phase_becomes(&self, id: Uuid, phase: &str) -> Option<String> {
        let mut now = None;
        for _ in 0..600 {
            let mut admin = self.tdb.admin().await;
            now = sqlx::query_scalar("SELECT phase FROM org_node_offboarding WHERE tenant_id = $1 AND id = $2")
                .bind(self.b.uuid())
                .bind(id)
                .fetch_one(&mut admin)
                .await
                .unwrap();
            if now.as_deref() == Some(phase) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        now
    }

    /// The offboarding's `counts`.
    async fn counts(&self, id: Uuid) -> Value {
        let mut admin = self.tdb.admin().await;
        sqlx::query_scalar("SELECT counts FROM org_node_offboarding WHERE tenant_id = $1 AND id = $2")
            .bind(self.b.uuid())
            .bind(id)
            .fetch_one(&mut admin)
            .await
            .unwrap()
    }
}

/// R39: the grace period is the larger of the tenant's delay and the platform's floor.
#[sqlx::test(migrations = false)]
async fn delay_floor_wins(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::with_settings(
        pool,
        connect,
        &[
            ("org-tree.offboarding.purge-delay-hours", "1"),
            ("org-tree.offboarding.min-purge-delay-hours", "48"),
        ],
    )
    .await;
    let tree = Tree::new(&h).await;
    let id = h.offboard(tree.north).await;
    assert_eq!(h.exported(id).await.0, "EXPORTED");
    let (status, body) = h.confirm(id).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let hours = h.grace_hours(id).await;
    assert!((hours - 48.0).abs() < 0.01, "the floor wins: {hours} h");
    // The job is due at `notBefore`, not before.
    let due = h.purge_jobs_due_in(id).await;
    assert_eq!(due.len(), 1, "{due:?}");
    assert!(due[0] > 47.0 * 3600.0, "{due:?}");
}

/// R39: `notBefore` is fixed on the row; a later change of the delay moves no scheduled purge.
#[sqlx::test(migrations = false)]
async fn a_later_setting_moves_no_scheduled_purge(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let tree = Tree::new(&h).await;
    let id = h.offboard(tree.north).await;
    assert_eq!(h.exported(id).await.0, "EXPORTED");
    let (status, body) = h.confirm(id).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let before = h.grace_hours(id).await;
    assert!((before - 24.0).abs() < 0.01, "the default 24 h: {before}");
    let value = json!({"data": {"type": "setting-values", "attributes": {
        "scope": "tenant", "key": "org-tree.offboarding.purge-delay-hours", "value": 0}}});
    let (status, body) = h
        .call(
            Method::POST,
            &format!("/{}/api/admin/setting-values", h.b.slug),
            &h.b,
            Some(h.b.admin),
            Some(value),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(h.grace_hours(id).await, before);
    assert_eq!(h.status_becomes(id, "PURGE_SCHEDULED").await, "PURGE_SCHEDULED");
    let due = h.purge_jobs_due_in(id).await;
    assert_eq!(due.len(), 1, "{due:?}");
    assert!(due[0] > 23.0 * 3600.0, "{due:?}");
}

/// R40: a purge job that runs before `notBefore` erases nothing and waits for it; at
/// `notBefore` the purge runs.
#[sqlx::test(migrations = false)]
async fn runs_at_not_before(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::new(pool, connect).await;
    let w = world(&h).await;
    let id = h.offboard(w.tree.north).await;
    assert_eq!(h.exported(id).await.0, "EXPORTED");
    let (status, body) = h.confirm(id).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    // The job forced due an hour early.
    let mut admin = h.tdb.admin().await;
    sqlx::query(
        "UPDATE org_node_offboarding SET not_before = now() + interval '1 hour' WHERE tenant_id = $1 AND id = $2",
    )
    .bind(h.b.uuid())
    .bind(id)
    .execute(&mut admin)
    .await
    .unwrap();
    sqlx::query("UPDATE job_queue SET run_at = now() WHERE tenant_id = $1 AND kind = 'core.org-node.purge'")
        .bind(h.b.uuid())
        .execute(&mut admin)
        .await
        .unwrap();
    drop(admin);
    // It runs, finds the row not due, and enqueues itself again at `notBefore`.
    let mut due = Vec::new();
    for _ in 0..600 {
        due = h.purge_jobs_due_in(id).await;
        if due.len() == 1 && due[0] > 3000.0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(due.len() == 1 && due[0] > 3000.0 && due[0] <= 3600.0, "{due:?}");
    assert_eq!(h.status_becomes(id, "PURGE_SCHEDULED").await, "PURGE_SCHEDULED");
    assert_eq!(
        h.scalar_i64(
            "SELECT count(*) FROM org_node_purged_record WHERE tenant_id = $1 AND offboarding_id = $2",
            h.b.uuid(),
            id
        )
        .await,
        0
    );
    // At `notBefore` it runs.
    let mut admin = h.tdb.admin().await;
    sqlx::query("UPDATE org_node_offboarding SET not_before = now() WHERE tenant_id = $1 AND id = $2")
        .bind(h.b.uuid())
        .bind(id)
        .execute(&mut admin)
        .await
        .unwrap();
    sqlx::query("UPDATE job_queue SET run_at = now() WHERE tenant_id = $1 AND kind = 'core.org-node.purge'")
        .bind(h.b.uuid())
        .execute(&mut admin)
        .await
        .unwrap();
    drop(admin);
    assert_eq!(h.status_becomes(id, "PURGED").await, "PURGED");
}

/// R39: a domain at a node of S blocks the confirm until it is removed.
#[sqlx::test(migrations = false)]
async fn a_domain_blocks_the_confirm(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::with_settings(pool, connect, &[NO_DELAY]).await;
    let tree = Tree::new(&h).await;
    let domain = Uuid::now_v7();
    let mut admin = h.tdb.admin().await;
    sqlx::query(
        "INSERT INTO org_node_domain (id, tenant_id, host, org_node_id, status, token, record_name) \
         VALUES ($1, $2, 'portal.tenant-b.example.com', $3, 'PENDING', repeat('a', 43), '_kn.portal.tenant-b.example.com')",
    )
    .bind(domain)
    .bind(h.b.uuid())
    .bind(tree.north_1)
    .execute(&mut admin)
    .await
    .unwrap();
    drop(admin);
    let id = h.offboard(tree.north).await;
    assert_eq!(h.exported(id).await.0, "EXPORTED");
    let (status, body) = h.confirm(id).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["errors"][0]["code"], json!("ORG_NODE_PURGE_BLOCKED"), "{body}");
    assert_eq!(
        body["errors"][0]["meta"]["blockers"],
        json!([{"kind": "domain", "id": domain}]),
        "{body}"
    );
    assert_eq!(h.status_becomes(id, "EXPORTED").await, "EXPORTED");
    // Removing a domain passes the freeze; then the confirm passes.
    let mut admin = h.tdb.admin().await;
    sqlx::query("DELETE FROM org_node_domain WHERE tenant_id = $1 AND id = $2")
        .bind(h.b.uuid())
        .bind(domain)
        .execute(&mut admin)
        .await
        .unwrap();
    drop(admin);
    let (status, body) = h.confirm(id).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(h.status_becomes(id, "PURGED").await, "PURGED");
}

/// R39: slice 09's node-bound sign-in configuration (here an email domain) at a node of S blocks
/// the confirm as `{kind: config}` until it is removed, and none is added at a frozen node.
#[sqlx::test(migrations = false)]
async fn node_bound_config_blocks_the_confirm(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::with_settings(pool, connect, &[NO_DELAY]).await;
    let tree = Tree::new(&h).await;
    let insert = "INSERT INTO org_node_email_domain (id, tenant_id, domain, org_node_id, status, token, record_name) \
         VALUES ($1, $2, $3, $4, 'PENDING', repeat('a', 43), '_kn.' || $3)";
    let domain = Uuid::now_v7();
    let mut admin = h.tdb.admin().await;
    sqlx::query(insert)
        .bind(domain)
        .bind(h.b.uuid())
        .bind("north.tenant-b.example.com")
        .bind(tree.north_1)
        .execute(&mut admin)
        .await
        .unwrap();
    drop(admin);
    let id = h.offboard(tree.north).await;
    assert_eq!(h.exported(id).await.0, "EXPORTED");
    // The freeze: no email domain is added at a frozen node.
    let mut admin = h.tdb.admin().await;
    let refused = sqlx::query(insert)
        .bind(Uuid::now_v7())
        .bind(h.b.uuid())
        .bind("other.tenant-b.example.com")
        .bind(tree.north_1)
        .execute(&mut admin)
        .await
        .unwrap_err();
    assert!(refused.to_string().contains("frozen"), "{refused}");
    drop(admin);
    let (status, body) = h.confirm(id).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["errors"][0]["code"], json!("ORG_NODE_PURGE_BLOCKED"), "{body}");
    assert_eq!(
        body["errors"][0]["meta"]["blockers"],
        json!([{"kind": "config", "collection": "org-node-email-domains", "id": domain}]),
        "{body}"
    );
    // Removing it passes the freeze; then the confirm passes.
    let mut admin = h.tdb.admin().await;
    sqlx::query("DELETE FROM org_node_email_domain WHERE tenant_id = $1 AND id = $2")
        .bind(h.b.uuid())
        .bind(domain)
        .execute(&mut admin)
        .await
        .unwrap();
    drop(admin);
    let (status, body) = h.confirm(id).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(h.status_becomes(id, "PURGED").await, "PURGED");
}

/// R40: a purge stopped right after any step's commit, at every phase, resumes from the row's
/// phase and cursor in a fresh job, and ends exactly as an unstopped purge: nothing outside S
/// changed, in either tenant.
#[sqlx::test(migrations = false)]
async fn resumes_after_a_crash_at_each_phase(pool: PgPoolOptions, connect: PgConnectOptions) {
    crate::org_lifecycle::purge::STOP_AFTER_EACH_STEP.store(true, std::sync::atomic::Ordering::SeqCst);
    let h = Harness::with_settings(pool, connect, &[NO_DELAY]).await;
    let w = world(&h).await;
    let nodes = vec![w.tree.north, w.tree.north_1];
    let shared = vec![w.tree.lead, w.tree.member, w.owned];
    let mut records = w.inside.clone();
    records.push(w.deleted);
    let before_b = h.fingerprint(h.b.uuid(), &nodes, &shared, &records).await;
    let before_a = h.fingerprint(h.a.uuid(), &[], &[], &[]).await;

    let id = h.offboard(w.tree.north).await;
    assert_eq!(h.exported(id).await.0, "EXPORTED");
    let (status, body) = h.confirm(id).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    // Every phase is seen on the row between two jobs.
    let mut seen = std::collections::BTreeSet::new();
    for _ in 0..1200 {
        let mut admin = h.tdb.admin().await;
        let (status, phase): (String, Option<String>) =
            sqlx::query_as("SELECT status, phase FROM org_node_offboarding WHERE tenant_id = $1 AND id = $2")
                .bind(h.b.uuid())
                .bind(id)
                .fetch_one(&mut admin)
                .await
                .unwrap();
        if let Some(phase) = phase {
            seen.insert(phase);
        }
        if status == "PURGED" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert_eq!(h.status_becomes(id, "PURGED").await, "PURGED");
    assert!(seen.len() >= 3, "the purge stopped between phases: {seen:?}");

    assert_eq!(h.fingerprint(h.b.uuid(), &nodes, &shared, &records).await, before_b);
    assert_eq!(h.fingerprint(h.a.uuid(), &[], &[], &[]).await, before_a);
    let mut admin = h.tdb.admin().await;
    let ledger: Vec<Uuid> = sqlx::query_scalar(
        "SELECT record_id FROM org_node_purged_record WHERE tenant_id = $1 AND offboarding_id = $2 ORDER BY record_id",
    )
    .bind(h.b.uuid())
    .bind(id)
    .fetch_all(&mut admin)
    .await
    .unwrap();
    let mut expected = w.inside.clone();
    expected.sort();
    assert_eq!(ledger, expected, "each record once in the ledger");
    let counts = h.counts(id).await;
    assert_eq!(counts["purgedNodes"], json!(2), "{counts}");
    assert_eq!(counts["anonymizedUsers"], json!(1), "{counts}");
    assert_eq!(h.events("org-node.purged").await.len(), 1);
    assert_eq!(h.events("user.anonymized").await.len(), 1);
    let left: i64 = sqlx::query_scalar(
        "SELECT (SELECT count(*) FROM org_node WHERE tenant_id = $1 AND id = ANY($2)) \
              + (SELECT count(*) FROM data_record_version WHERE tenant_id = $1 AND record_id = ANY($3))",
    )
    .bind(h.b.uuid())
    .bind(&nodes)
    .bind(&records)
    .fetch_one(&mut admin)
    .await
    .unwrap();
    assert_eq!(left, 0);
}

/// R44: a record that was at S and moved out before the offboarding keeps its whole history.
#[sqlx::test(migrations = false)]
async fn a_record_moved_out_keeps_its_history(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::with_settings(pool, connect, &[NO_DELAY]).await;
    let w = world(&h).await;
    let t = &h.b;
    let cases = h.collection_id(t, CASES).await;
    let (status, body) = h
        .patch(
            t,
            t.admin,
            "collections",
            &cases.to_string(),
            json!({"trackHistory": true}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let kept = h.placed(t, CASES, w.tree.north_1, "kept", None).await;
    let moved = h.placed(t, CASES, w.tree.north_1, "moved", None).await;
    let body = json!({"data": {"type": CASES, "id": moved, "attributes": {"title": "moved out"},
        "relationships": {"orgNode": {"data": {"type": "org-nodes", "id": w.tree.south}}}}});
    let (status, answer) = h
        .call(
            Method::PATCH,
            &api_path(t, &format!("{CASES}/{moved}")),
            t,
            Some(t.admin),
            Some(body),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    let versions = "SELECT count(*) FROM data_record_version WHERE tenant_id = $1 AND record_id = $2";
    let before = h.scalar_i64(versions, t.uuid(), moved).await;
    assert!(before >= 1, "{before}");
    // A tracked record deleted at S before the offboarding: its versions name its node, so the
    // purge finds and erases them (found by the acceptance run: the snapshot left `orgNode` out).
    let gone = h.placed(t, CASES, w.tree.north_1, "gone", None).await;
    let (status, body) = h.delete(t, t.admin, CASES, &gone.to_string()).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    assert!(h.scalar_i64(versions, t.uuid(), gone).await >= 2);

    let id = h.offboard(w.tree.north).await;
    assert_eq!(h.exported(id).await.0, "EXPORTED");
    let (status, body) = h.confirm(id).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(h.status_becomes(id, "PURGED").await, "PURGED");
    assert_eq!(h.scalar_i64(versions, t.uuid(), moved).await, before);
    assert_eq!(
        h.scalar_i64(versions, t.uuid(), kept).await,
        0,
        "a record purged at S keeps none"
    );
    assert_eq!(
        h.scalar_i64(versions, t.uuid(), gone).await,
        0,
        "a record deleted at S before the offboarding keeps none"
    );
    let (status, _) = h
        .call(
            Method::GET,
            &api_path(t, &format!("{CASES}/{moved}")),
            t,
            Some(t.admin),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK);
}

/// R48, R49: S's tokens are revoked whoever holds them, and a user who held several
/// assignments at S is anonymized once.
#[sqlx::test(migrations = false)]
async fn revokes_the_pats_and_enqueues_each_user_once(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::with_settings(pool, connect, &[NO_DELAY]).await;
    let w = world(&h).await;
    let t = &h.b;
    // `owned` also holds an assignment at North: two in S.
    let (status, body) = h.assign(t, t.admin, w.owned, w.tree.north, w.tree.member_profile).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    // A token bound at North-1 for the shared member, one for the owned user.
    let mut tokens = Vec::new();
    for (user, assignment) in [(w.tree.member, Some(w.tree.member_at_north_1)), (w.owned, None)] {
        let assignment = match assignment {
            Some(a) => a,
            None => {
                let mut admin = h.tdb.admin().await;
                sqlx::query_scalar(
                    "SELECT id FROM org_assignment WHERE tenant_id = $1 AND user_id = $2 AND org_node_id = $3",
                )
                .bind(t.uuid())
                .bind(user)
                .bind(w.tree.north_1)
                .fetch_one(&mut admin)
                .await
                .unwrap()
            }
        };
        let mint = json!({"data": {"type": "personal-access-tokens",
            "attributes": {"name": "at-north-1",
                "expiresAt": (jiff::Timestamp::now() + jiff::SignedDuration::from_hours(24)).to_string()},
            "relationships": {"orgAssignment": {"data": {"type": "org-assignments", "id": assignment}}}}});
        let (status, body) = h
            .call(
                Method::POST,
                &format!("/{}/api/admin/users/{user}/tokens", t.slug),
                t,
                Some(t.admin),
                Some(mint),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        tokens.push(crate::testing::parse_any(body["data"]["id"].as_str().unwrap()).unwrap());
    }
    let id = h.offboard(w.tree.north).await;
    assert_eq!(h.exported(id).await.0, "EXPORTED");
    let (status, body) = h.confirm(id).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(h.status_becomes(id, "PURGED").await, "PURGED");
    let live: i64 = {
        let mut admin = h.tdb.admin().await;
        sqlx::query_scalar(
            "SELECT count(*) FROM personal_access_token WHERE tenant_id = $1 AND id = ANY($2) AND revoked_at IS NULL",
        )
        .bind(t.uuid())
        .bind(&tokens)
        .fetch_one(&mut admin)
        .await
        .unwrap()
    };
    assert_eq!(live, 0, "no token bound at S is left live");
    let anonymized = h.events("user.anonymized").await;
    assert_eq!(anonymized.len(), 1, "one user, once");
    let counts = h.counts(id).await;
    assert_eq!(counts["anonymizedUsers"], json!(1), "{counts}");
    // The shared member keeps its account.
    let mut admin = h.tdb.admin().await;
    let status: String = sqlx::query_scalar("SELECT status FROM platform_user WHERE tenant_id = $1 AND id = $2")
        .bind(t.uuid())
        .bind(w.tree.member)
        .fetch_one(&mut admin)
        .await
        .unwrap();
    assert_eq!(status, "ACTIVE");
}

/// R49: an assignment granted outside S while the purge runs is seen under the user's lock and
/// keeps the account.
#[sqlx::test(migrations = false)]
async fn an_assignment_granted_elsewhere_meanwhile_keeps_the_account(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::with_settings(pool, connect, &[NO_DELAY]).await;
    let w = world(&h).await;
    let t = &h.b;
    *crate::org_lifecycle::purge::HOLD_AT.lock().unwrap() = Some(core_org_tree::lifecycle::phase::USERS);
    let id = h.offboard(w.tree.north).await;
    assert_eq!(h.exported(id).await.0, "EXPORTED");
    let (status, body) = h.confirm(id).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        h.phase_becomes(id, core_org_tree::lifecycle::phase::USERS)
            .await
            .as_deref(),
        Some(core_org_tree::lifecycle::phase::USERS)
    );
    // S's assignments are gone; the owned user now has none, and gets one at South.
    let (status, body) = h.assign(t, t.admin, w.owned, w.tree.south, w.tree.member_profile).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    *crate::org_lifecycle::purge::HOLD_AT.lock().unwrap() = None;
    assert_eq!(h.status_becomes(id, "PURGED").await, "PURGED");
    let mut admin = h.tdb.admin().await;
    let (status, email): (String, Option<String>) =
        sqlx::query_as("SELECT status, email FROM platform_user WHERE tenant_id = $1 AND id = $2")
            .bind(t.uuid())
            .bind(w.owned)
            .fetch_one(&mut admin)
            .await
            .unwrap();
    assert_eq!(status, "ACTIVE");
    assert!(email.is_some());
    assert!(h.events("user.anonymized").await.is_empty());
}

/// R53: a purged node's `externalKey` is free again, and a type only tombstones name can be
/// deleted.
#[sqlx::test(migrations = false)]
async fn tombstones_hold_no_key_or_type(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::with_settings(pool, connect, &[NO_DELAY]).await;
    let tree = Tree::new(&h).await;
    let t = &h.b;
    let body = json!({"data": {"type": "org-nodes", "id": tree.north_1, "attributes": {"externalKey": "crm-42"}}});
    let (status, answer) = h
        .call(
            Method::PATCH,
            &api_path(t, &format!("org-nodes/{}", tree.north_1)),
            t,
            Some(t.admin),
            Some(body),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    let id = h.offboard(tree.north).await;
    assert_eq!(h.exported(id).await.0, "EXPORTED");
    let (status, body) = h.confirm(id).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(h.status_becomes(id, "PURGED").await, "PURGED");
    let (status, body) = h
        .call(
            Method::GET,
            &api_path(t, &format!("org-node-tombstones/{}", tree.north_1)),
            t,
            Some(t.admin),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["attributes"]["externalKey"], json!("crm-42"), "{body}");
    assert!(body["data"]["attributes"].get("name").is_none(), "{body}");
    // The type `branch` only North-1 had: its tombstone holds no reference to it.
    let (status, body) = h
        .get(&api_path(t, "org-node-types?filter[name]=branch"), t, t.admin)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let branch = body["data"][0]["id"].as_str().unwrap().to_owned();
    let (status, body) = h.delete(t, t.admin, "org-node-types", &branch).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    // The key is free: a new node takes it.
    let node = json!({"data": {"type": "org-nodes",
        "attributes": {"name": "North-1 again", "nodeType": "region", "externalKey": "crm-42"},
        "relationships": {"parent": {"data": {"type": "org-nodes", "id": t.uuid()}}}}});
    let (status, body) = h
        .call(Method::POST, &api_path(t, "org-nodes"), t, Some(t.admin), Some(node))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}

/// R41: the purge first ends S's unfinished work with reason `node-purged` (here a run bound
/// after the suspension's cutoff, which R17's ending left), then deletes it; work outside S runs on.
#[sqlx::test(migrations = false)]
async fn ends_unfinished_work_first(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::with_settings(pool, connect, &[NO_DELAY]).await;
    let tree = Tree::new(&h).await;
    let inside = h.run_bound(tree.north_1, tree.member_at_north_1, 3600).await;
    let outsider_at_south: Uuid = {
        let mut admin = h.tdb.admin().await;
        sqlx::query_scalar("SELECT id FROM org_assignment WHERE tenant_id = $1 AND user_id = $2 AND org_node_id = $3")
            .bind(h.b.uuid())
            .bind(tree.outsider)
            .bind(tree.south)
            .fetch_one(&mut admin)
            .await
            .unwrap()
    };
    let outside = h.run_bound(tree.south, outsider_at_south, 0).await;
    let id = h.offboard(tree.north).await;
    assert_eq!(h.exported(id).await, ("EXPORTED".to_owned(), None));
    assert_eq!(
        h.run_status(inside).await.0,
        "RUNNING",
        "bound after the cutoff: R17 left it"
    );
    let (status, body) = h.confirm(id).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(h.status_becomes(id, "PURGED").await, "PURGED");
    let ended = h.events("work.org-context-ended").await;
    let purged: Vec<_> = ended
        .iter()
        .filter(|e| e.details["reason"] == json!("node-purged"))
        .collect();
    assert_eq!(
        purged.len(),
        1,
        "{:?}",
        ended.iter().map(|e| &e.details).collect::<Vec<_>>()
    );
    assert_eq!(purged[0].details["kind"], json!("flow-run"));
    let left = h
        .scalar_i64(
            "SELECT count(*) FROM flow_run WHERE tenant_id = $1 AND id = $2",
            h.b.uuid(),
            inside,
        )
        .await;
    assert_eq!(left, 0, "then deleted with S");
    assert_eq!(h.run_status(outside).await.0, "RUNNING", "work outside S runs on");
}

/// One row at North-1 of each table R42 and R46's `PURGED` list, written straight into the
/// tables (after the export, with the freeze trigger off for this session: the purge, not the
/// export, is under test). The document's stored bytes are added to the tenant's usage.
async fn seed_each_purged_table(h: &Harness, tree: &Tree, stored: i64) {
    let t = h.b.uuid();
    let n = tree.north_1;
    let a = tree.member_at_north_1;
    let u = tree.member;
    let run = Uuid::now_v7();
    let job = Uuid::now_v7();
    let request = Uuid::now_v7();
    let snapshot = Uuid::now_v7();
    let calc = Uuid::now_v7();
    let definitions = Uuid::now_v7();
    let page_job = Uuid::now_v7();
    let (open_form, signed_form, signed_document) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
    let generation = "g".repeat(130);
    let statements: Vec<String> = vec![
        format!(
            "INSERT INTO job_queue (id, tenant_id, kind, payload, run_at, max_attempts, backoff_seconds, \
             timeout_seconds, org_node_id, org_assignment_id, bound_at) VALUES ('{page_job}', '{t}', 'test.never', '{{}}', \
             now() + interval '1 day', 1, 0, 60, '{n}', '{a}', now())"
        ),
        format!(
            "INSERT INTO job_queue_dead (id, tenant_id, kind, payload, attempts, max_attempts, backoff_seconds, \
             timeout_seconds, reason, org_node_id, org_assignment_id, bound_at) VALUES ('{}', '{t}', 'test.never', \
             '{{}}', 1, 1, 0, 60, 'test', '{n}', '{a}', now())",
            Uuid::now_v7()
        ),
        format!(
            "INSERT INTO outbox_dead (partition, seq, id, tenant_id, kind, headers, payload, reason, org_node_id) \
             VALUES (0, 9000000000000001, '{}', '{t}', 'test', '{{}}', '\\x00', 'test', '{n}')",
            Uuid::now_v7()
        ),
        format!(
            "INSERT INTO flow_run (id, tenant_id, flow_name, flow_version, status, trigger, actor_source, \
             flow_display_name, org_node_id, org_assignment_id, bound_at) VALUES ('{run}', '{t}', 'seeded', 1, \
             'SUCCEEDED', '{{}}', 'CALLER', 'Seeded', '{n}', '{a}', now())"
        ),
        format!(
            "INSERT INTO flow_run_step (id, tenant_id, run_id, sequence, state_name, state_type, status, started_at, \
             org_node_id) VALUES ('{}', '{t}', '{run}', 1, 'Done', 'Succeed', 'SUCCEEDED', now(), '{n}')",
            Uuid::now_v7()
        ),
        format!(
            "INSERT INTO flow_signal (id, tenant_id, run_id, name, key, status, org_node_id) VALUES ('{}', '{t}', \
             '{run}', 'go', 'k', 'DISCARDED', '{n}')",
            Uuid::now_v7()
        ),
        format!(
            "INSERT INTO bulk_job (id, tenant_id, operation, collection, collection_ref_id, format, file_bytes, \
             status, rows_total, org_node_id, org_assignment_id, bound_at) VALUES ('{job}', '{t}', 'insert', 'cases', \
             '{}', 'csv', 1, 'CANCELLED', 1, '{n}', '{a}', now())",
            Uuid::now_v7()
        ),
        format!(
            "INSERT INTO bulk_job_row (id, tenant_id, job_id, row, cells, org_node_id) VALUES ('{}', '{t}', '{job}', \
             1, '[]', '{n}')",
            Uuid::now_v7()
        ),
        format!(
            "INSERT INTO bulk_job_result (id, tenant_id, job_id, collection_ref_id, row, outcome, org_node_id) \
             VALUES ('{}', '{t}', '{job}', '{}', 1, 'FAILED', '{n}')",
            Uuid::now_v7(),
            Uuid::now_v7()
        ),
        format!(
            "INSERT INTO approval_request (id, tenant_id, collection_name, record_id, status, submitted_by, pinned, \
             record_editability, org_node_id) VALUES ('{request}', '{t}', 'cases', '{}', 'RECALLED', '{u}', '{{}}', \
             'LOCKED', '{n}')",
            Uuid::now_v7()
        ),
        format!(
            "INSERT INTO approval_assignment (id, tenant_id, request_id, approver_id, status, step, step_index, \
             collection_name, record_id, submitted_by, org_node_id) VALUES ('{}', '{t}', '{request}', '{u}', \
             'CANCELLED', 'one', 0, 'cases', '{}', '{u}', '{n}')",
            Uuid::now_v7(),
            Uuid::now_v7()
        ),
        format!(
            "INSERT INTO document (id, tenant_id, name, template, template_version, collection, record, locale, \
             time_zone, page_count, byte_size, sha256, viewer_pages, generated_by, generated_via, stored_bytes, \
             org_node_id) VALUES ('{}', '{t}', 'seeded.pdf', 'seeded', 1, 'cases', '{}', 'en', 'UTC', 1, {stored}, \
             '{}', 0, '{u}', 'api', {stored}, '{n}')",
            Uuid::now_v7(),
            Uuid::now_v7(),
            "0".repeat(64)
        ),
        format!(
            "INSERT INTO document_usage (id, tenant_id, bytes) VALUES ('{}', '{t}', {both}) \
             ON CONFLICT (tenant_id) DO UPDATE SET bytes = document_usage.bytes + {both}",
            Uuid::now_v7(),
            both = 2 * stored
        ),
        // Kn-dev spec p6/17: a form in review with its review, and a signed one with its evidence and
        // its document, each on a revision only it uses.
        format!(
            "INSERT INTO document (id, tenant_id, name, template, template_version, collection, record, locale, \
             time_zone, page_count, byte_size, viewer_pages, generated_by, generated_via, kind, stored_bytes, \
             org_node_id) VALUES ('{signed_document}', '{t}', 'signed.pdf', 'seeded-form', 1, 'cases', '{}', 'en', \
             'UTC', 1, {stored}, 0, '{u}', 'form', 'form', {stored}, '{n}')",
            Uuid::now_v7()
        ),
        format!(
            "INSERT INTO form_template_revision (id, tenant_id, template_id, template, version, definition, source, \
             source_sha256, blank, pages) SELECT r.id::uuid, '{t}', '{}', 'seeded-form', r.version, '{{}}', '\\x00', \
             repeat('0', 64), '\\x00', '[]' FROM (VALUES ('{open_form}', 1), ('{signed_form}', 2)) AS r (id, version)",
            Uuid::now_v7()
        ),
        format!(
            "INSERT INTO form_document (id, tenant_id, org_node_id, revision_id, template_id, template, \
             template_version, label, collection, record, signer, status, answers, started_by, started_via, \
             signed_at, document_id) SELECT f.id::uuid, '{t}', '{n}', f.id::uuid, '{}', 'seeded-form', 1, 'Seeded', \
             'cases', '{}', '{u}', f.status, decode(repeat('00', 47), 'hex'), '{u}', 'api', f.signed_at::timestamptz, \
             f.document::uuid FROM (VALUES ('{open_form}', 'in-review', NULL, NULL), \
             ('{signed_form}', 'signed', '2027-01-04T00:00:00Z', '{signed_document}')) \
             AS f (id, status, signed_at, document)",
            Uuid::now_v7(),
            Uuid::now_v7()
        ),
        format!(
            "INSERT INTO form_review (id, tenant_id, form_document_id, challenge_hash, content_digest, content, pdf, \
             page_count, expires_at) VALUES ('{}', '{t}', '{open_form}', decode(repeat('00', 32), 'hex'), \
             repeat('0', 64), decode(repeat('00', 47), 'hex'), decode(repeat('00', 47), 'hex'), 1, now())",
            Uuid::now_v7()
        ),
        format!(
            "INSERT INTO form_evidence (id, tenant_id, form_document_id, review_id, challenge_hash, signer, method, \
             content_digest, signed_at, evidence) VALUES ('{}', '{t}', '{signed_form}', '{}', \
             decode(repeat('00', 32), 'hex'), '{u}', 'typed', repeat('0', 64), now(), decode(repeat('00', 47), 'hex'))",
            Uuid::now_v7(),
            Uuid::now_v7()
        ),
        format!(
            "INSERT INTO org_node_invitation (id, tenant_id, org_node_id, inviter_id, binding_node_id, profile_id, \
             org_assignment_id, user_id, existing_user, user_type, subject_generation, initiator) VALUES ('{}', \
             '{t}', '{n}', '{}', '{t}', '{}', '{a}', '{u}', true, 'INTERNAL', '{generation}', '{{}}')",
            Uuid::now_v7(),
            h.b.admin,
            tree.member_profile
        ),
        format!(
            "INSERT INTO org_node_usage (id, tenant_id, org_node_id, meter, used, updated_at) VALUES ('{}', '{t}', \
             '{n}', 'seeded', 1, now())",
            Uuid::now_v7()
        ),
        format!(
            "INSERT INTO org_node_period_usage (id, tenant_id, org_node_id, key, period_start, used, updated_at) \
             VALUES ('{}', '{t}', '{n}', 'seeded', date_trunc('month', now()), 1, now())",
            Uuid::now_v7()
        ),
        // Kn-dev spec p10/01-p10/19: the tables the later slices added (R46).
        format!(
            "INSERT INTO data_snapshot (id, tenant_id, org_node_id, spec, algorithm, digest, item_count, byte_size, \
             captured_at) VALUES ('{snapshot}', '{t}', '{n}', 'seeded', 'sha256', '{}', 1, 1, now())",
            "0".repeat(64)
        ),
        format!(
            "INSERT INTO data_snapshot_item (id, tenant_id, org_node_id, snapshot_id, ordinal, kind, item_key, \
             digest) VALUES ('{}', '{t}', '{n}', '{snapshot}', 1, 'record', '{{}}', '{}')",
            Uuid::now_v7(),
            "0".repeat(64)
        ),
        format!(
            "INSERT INTO calculation_run (id, tenant_id, org_node_id, kind, key, version, mode, subjects, status, \
             owner_id) VALUES ('{calc}', '{t}', '{n}', 'seeded', 'seeded', 1, 'CALCULATE', '[]', 'CLOSED', '{u}')"
        ),
        format!(
            "INSERT INTO calculation_subject (id, tenant_id, org_node_id, run_id, ordinal, subject_id, status) \
             VALUES ('{}', '{t}', '{n}', '{calc}', 1, '{}', 'SUCCEEDED')",
            Uuid::now_v7(),
            Uuid::now_v7()
        ),
        format!(
            "INSERT INTO calculation_subject_input (id, tenant_id, org_node_id, run_id, ordinal, document, bytes) \
             VALUES ('{}', '{t}', '{n}', '{calc}', 1, '{{}}', 2)",
            Uuid::now_v7()
        ),
        format!(
            "INSERT INTO defined_value_revalidation_job (id, tenant_id, org_node_id, owner_id, request, page_job_id) \
             VALUES ('{}', '{t}', '{n}', '{u}', '{{}}', '{page_job}')",
            Uuid::now_v7()
        ),
        format!(
            "INSERT INTO defined_value_revalidation_page_record (tenant_id, job_id, record_id, org_node_id) \
             VALUES ('{t}', '{page_job}', '{}', '{n}')",
            Uuid::now_v7()
        ),
        format!(
            "INSERT INTO defined_value_revalidation_result (id, tenant_id, org_node_id, run, record_collection, \
             record_id, field) VALUES ('{}', '{t}', '{n}', 'seeded', 'cases', '{}', 'seeded')",
            Uuid::now_v7(),
            Uuid::now_v7()
        ),
        format!(
            "INSERT INTO field_definition_set (id, tenant_id, org_node_id, field_id, selector_hash, effective_from) \
             VALUES ('{definitions}', '{t}', '{n}', '{}', 'seeded', current_date)",
            Uuid::now_v7()
        ),
        format!(
            "INSERT INTO field_definition (id, tenant_id, org_node_id, set_id, key, label, type) \
             VALUES ('{}', '{t}', '{n}', '{definitions}', 'seeded', 'Seeded', 'STRING')",
            Uuid::now_v7()
        ),
        format!(
            "INSERT INTO llm_call (id, tenant_id, org_node_id, status) VALUES ('{}', '{t}', '{n}', 'SUCCEEDED')",
            Uuid::now_v7()
        ),
        format!(
            "INSERT INTO record_transition (id, tenant_id, org_node_id, collection_name, record_id, lifecycle, \
             to_state, change_source) VALUES ('{}', '{t}', '{n}', 'cases', '{}', 'seeded', 'done', 'API')",
            Uuid::now_v7(),
            Uuid::now_v7()
        ),
        format!(
            "INSERT INTO record_entry (id, tenant_id, org_node_id, entry_type, record_collection, record_id, \
             title) VALUES ('{}', '{t}', '{n}', 'note', 'cases', '{}', 'seeded')",
            Uuid::now_v7(),
            Uuid::now_v7()
        ),
        format!(
            "INSERT INTO audit_touch_window (id, tenant_id, actor_id, collection, record_id, window_id, \
             first_event_id, org_node_id, window_ends_at) VALUES ('{}', '{t}', '{u}', 'cases', '{}', '{}', '{}', \
             '{n}', now())",
            Uuid::now_v7(),
            Uuid::now_v7(),
            Uuid::now_v7(),
            Uuid::now_v7()
        ),
        format!(
            "INSERT INTO org_assignment_node (id, tenant_id, org_node_id, assignment_id, node_id) \
             VALUES ('{}', '{t}', '{n}', '{a}', '{n}')",
            Uuid::now_v7()
        ),
    ];
    let mut admin = h.tdb.admin().await;
    sqlx::query("SET session_replication_role = replica")
        .execute(&mut admin)
        .await
        .unwrap();
    for statement in statements {
        sqlx::QueryBuilder::<sqlx::Postgres>::new(statement.clone())
            .build()
            .execute(&mut admin)
            .await
            .unwrap_or_else(|e| panic!("{statement}: {e}"));
    }
    sqlx::query("SET session_replication_role = origin")
        .execute(&mut admin)
        .await
        .unwrap();
}

/// The tenant `b`'s `document_usage` bytes.
async fn usage(h: &Harness) -> i64 {
    let mut admin = h.tdb.admin().await;
    sqlx::query_scalar::<_, i64>("SELECT bytes FROM document_usage WHERE tenant_id = $1")
        .bind(h.b.uuid())
        .fetch_optional(&mut admin)
        .await
        .unwrap()
        .unwrap_or(0)
}

/// The tenant `b`'s form revisions, reviews and evidence: tables with no node of their own, which go
/// with their form (kn-dev spec p6/17 R34).
async fn form_rows(h: &Harness) -> [i64; 3] {
    [
        h.count("SELECT count(*) FROM form_template_revision WHERE tenant_id = $1", &h.b)
            .await,
        h.count("SELECT count(*) FROM form_review WHERE tenant_id = $1", &h.b)
            .await,
        h.count("SELECT count(*) FROM form_evidence WHERE tenant_id = $1", &h.b)
            .await,
    ]
}

/// The rows at `nodes` of each table `PURGED` lists, by table.
async fn rows_at(h: &Harness, nodes: &[Uuid]) -> Vec<(String, i64)> {
    let mut admin = h.tdb.admin().await;
    let mut found = Vec::new();
    for (table, _) in core_org_tree::lifecycle::PURGED {
        let sql = format!("SELECT count(*) FROM {table} WHERE tenant_id = $1 AND org_node_id = ANY($2)");
        let count: i64 = sqlx::QueryBuilder::<sqlx::Postgres>::new(sql)
            .build_query_scalar()
            .bind(h.b.uuid())
            .bind(nodes)
            .fetch_one(&mut admin)
            .await
            .unwrap();
        found.push((table.to_owned(), count));
    }
    found
}

/// R42, R46: one row at S of every table `PURGED` lists is gone after the purge (the node's
/// setting value and a bound token written through their APIs, the rest seeded), and the
/// documents' stored bytes leave the tenant's `document_usage` in the same purge (p6/12 C23).
#[sqlx::test(migrations = false)]
async fn one_row_of_each_table_at_s_and_lowers_document_usage(pool: PgPoolOptions, connect: PgConnectOptions) {
    let h = Harness::with_settings(pool, connect, &[NO_DELAY]).await;
    let tree = Tree::new(&h).await;
    let t = &h.b;
    let value = json!({"data": {"type": "setting-values",
        "attributes": {"scope": "org-node", "key": "ui.brand.name", "value": "North-1"},
        "relationships": {"orgNodeId": {"data": {"type": "org-nodes", "id": tree.north_1}}}}});
    let (status, body) = h
        .call(
            Method::POST,
            &admin_path(t, "setting-values"),
            t,
            Some(t.admin),
            Some(value),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let mint = json!({"data": {"type": "personal-access-tokens",
        "attributes": {"name": "at-north-1",
            "expiresAt": (jiff::Timestamp::now() + jiff::SignedDuration::from_hours(24)).to_string()},
        "relationships": {"orgAssignment": {"data": {"type": "org-assignments", "id": tree.member_at_north_1}}}}});
    let (status, body) = h
        .call(
            Method::POST,
            &format!("/{}/api/admin/users/{}/tokens", t.slug, tree.member),
            t,
            Some(t.admin),
            Some(mint),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");

    let id = h.offboard(tree.north).await;
    assert_eq!(h.exported(id).await.0, "EXPORTED");
    const STORED: i64 = 4096;
    let before = usage(&h).await;
    seed_each_purged_table(&h, &tree, STORED).await;
    assert_eq!(usage(&h).await, before + 2 * STORED);
    assert_eq!(
        form_rows(&h).await,
        [2, 1, 1],
        "the seeded forms' revisions, review and evidence"
    );
    let nodes = [tree.north, tree.north_1];
    let seeded = rows_at(&h, &nodes).await;
    for (table, count) in &seeded {
        assert!(*count > 0, "no row of {table} at S before the purge: {seeded:?}");
    }

    let (status, body) = h.confirm(id).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(h.status_becomes(id, "PURGED").await, "PURGED");
    let left = rows_at(&h, &nodes).await;
    assert!(left.iter().all(|(_, count)| *count == 0), "left at S: {left:?}");
    assert_eq!(form_rows(&h).await, [0, 0, 0], "what hangs off a form goes with it");
    assert_eq!(
        h.count(
            "SELECT count(*) FROM defined_value_revalidation_page_record WHERE tenant_id = $1",
            t
        )
        .await,
        0
    );
    assert_eq!(usage(&h).await, before, "the documents' bytes left the usage");
    let counts = h
        .scalar_i64(
            "SELECT coalesce((counts ->> 'purgedDocuments')::bigint, 0) FROM org_node_offboarding \
             WHERE tenant_id = $1 AND id = $2",
            h.b.uuid(),
            id,
        )
        .await;
    assert_eq!(counts, 2);
}
