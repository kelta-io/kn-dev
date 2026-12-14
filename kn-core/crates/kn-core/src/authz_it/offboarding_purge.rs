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
    async fn purge_collections(&self, t: &T) {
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
    async fn placed(&self, t: &T, collection: &str, node: Uuid, title: &str, case: Option<Uuid>) -> Uuid {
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
        Uuid::parse_str(answer["data"]["id"].as_str().unwrap()).unwrap()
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
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!(h.status_becomes(id, "PURGING").await, "PURGE_SCHEDULED");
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
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!(h.status_becomes(id, "PURGING").await, "CANCELLED");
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
