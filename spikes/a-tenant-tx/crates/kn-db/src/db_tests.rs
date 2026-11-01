//! White-box tests: they reach past the typed API (crate-private raw pool / connection) to
//! inspect what the session actually carries, and to show what would happen if the types were
//! bypassed. Plus the binding-overhead benchmark (`#[ignore]`, run in release).

use std::time::{Duration, Instant};

use sqlx::{PgConnection, Row};

use crate::{
    Binding, BypassPolicy, CollectionDef, Db, DbOptions, FieldDef, FieldType, Pagination,
    QueryRequest, TenantId, Value, begin_platform, begin_tenant, create_collection, insert, query,
};

fn url() -> String {
    std::env::var("KN_TEST_DATABASE_URL")
        .expect("KN_TEST_DATABASE_URL is not set; run ./run-suite.sh from the spike root")
}

/// Behind PgBouncer a client connection is not pinned to one server backend, so the
/// backend-identity assertions only hold on a direct connection.
fn direct() -> bool {
    std::env::var("KN_BEHIND_PGBOUNCER").is_err()
}

/// `KN_STATEMENT_CACHE=0` runs the suite with sqlx's prepared-statement cache off.
fn statement_cache() -> usize {
    std::env::var("KN_STATEMENT_CACHE")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(100)
}

async fn db(max_connections: u32, binding: Binding) -> Db {
    db_opts(&url(), max_connections, binding, None).await
}

/// A Db whose platform transactions switch to the BYPASSRLS role (BypassPolicy::PlatformRole).
async fn db_role(max_connections: u32) -> Db {
    db_opts(
        &url(),
        max_connections,
        Binding::Pipelined,
        Some("kn_platform"),
    )
    .await
}

async fn db_opts(url: &str, max_connections: u32, binding: Binding, role: Option<&str>) -> Db {
    Db::connect(
        url,
        DbOptions {
            max_connections,
            binding,
            statement_cache_capacity: statement_cache(),
            platform_role: role.map(str::to_owned),
            ..DbOptions::default()
        },
    )
    .await
    .unwrap()
}

fn def(prefix: &str) -> CollectionDef {
    CollectionDef::new(
        &format!("{prefix}_{}", uuid::Uuid::new_v4().simple()),
        vec![
            FieldDef::new("title", FieldType::String).unwrap(),
            FieldDef::new("qty", FieldType::Integer).unwrap(),
        ],
    )
    .unwrap()
}

async fn create(db: &Db, def: &CollectionDef, bypass: BypassPolicy) {
    let mut tx = begin_platform(db).await.unwrap();
    create_collection(&mut tx, def, bypass).await.unwrap();
    tx.commit().await.unwrap();
}

async fn seed(db: &Db, def: &CollectionDef, t: TenantId, n: i64) {
    let mut tx = begin_tenant(db, t).await.unwrap();
    for i in 0..n {
        insert(
            &mut tx,
            def,
            &[
                ("title", Value::Text(format!("r{i}"))),
                ("qty", Value::Int(i)),
            ],
        )
        .await
        .unwrap();
    }
    tx.commit().await.unwrap();
}

#[derive(Debug, PartialEq, Eq)]
struct Probe {
    pid: i32,
    tenant: Option<String>,
    platform: Option<String>,
}

async fn probe(conn: &mut PgConnection) -> Probe {
    probe_with(conn, true).await
}

/// `persistent = false` uses the unnamed statement (survives DISCARD ALL). Through PgBouncer
/// in transaction mode an unnamed statement *outside* a transaction can be parsed on one
/// backend and bound on another, so idle probes there use the named (persistent) form.
async fn probe_with(conn: &mut PgConnection, persistent: bool) -> Probe {
    // Distinct text per mode: sqlx reuses a cached named statement for identical SQL even when
    // asked for an unnamed one.
    let sql = if persistent {
        "SELECT pg_backend_pid() AS pid, \
         current_setting('app.current_tenant_id', true) AS tenant, \
         current_setting('app.platform_scope', true) AS platform"
    } else {
        "SELECT pg_backend_pid() AS pid, \
         current_setting('app.current_tenant_id', true) AS tenant, \
         current_setting('app.platform_scope', true) AS platform /* unnamed */"
    };
    let row = sqlx::query(sql)
        .persistent(persistent)
        .fetch_one(conn)
        .await
        .unwrap();
    Probe {
        pid: row.get("pid"),
        tenant: row.get("tenant"),
        platform: row.get("platform"),
    }
}

/// What an *unbound* statement on the (only) pooled connection reads right now.
async fn probe_idle(db: &Db) -> Probe {
    let mut conn = db.raw_pool().acquire().await.unwrap();
    probe(&mut conn).await
}

async fn count_unbound(db: &Db, def: &CollectionDef) -> i64 {
    let mut conn = db.raw_pool().acquire().await.unwrap();
    let sql = format!("SELECT count(*) FROM {}", def.table().quoted());
    sqlx::query_scalar(sqlx::AssertSqlSafe(sql))
        .fetch_one(&mut *conn)
        .await
        .unwrap()
}

fn never_a_tenant(p: &Probe, t: TenantId) {
    assert_ne!(
        p.tenant.as_deref(),
        Some(t.to_string().as_str()),
        "binding leaked: {p:?}"
    );
    assert!(
        matches!(p.tenant.as_deref(), None | Some("")),
        "idle session must carry no tenant: {p:?}"
    );
    assert_ne!(
        p.platform.as_deref(),
        Some("on"),
        "platform marker leaked: {p:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn idle_session_never_carries_a_tenant_after_commit_rollback_drop_or_panic() {
    for binding in [Binding::Pipelined, Binding::Parameterized] {
        let db = db(1, binding).await;
        let a = TenantId::new_random();

        // commit
        let mut tx = begin_tenant(&db, a).await.unwrap();
        let inside = probe(tx.conn()).await;
        assert_eq!(inside.tenant, Some(a.to_string()));
        assert_eq!(inside.platform.as_deref(), Some("off"));
        tx.commit().await.unwrap();
        let after = probe_idle(&db).await;
        if direct() {
            assert_eq!(after.pid, inside.pid, "pool of 1 must reuse the backend");
        }
        never_a_tenant(&after, a);

        // rollback
        let mut tx = begin_tenant(&db, a).await.unwrap();
        probe(tx.conn()).await;
        tx.rollback().await.unwrap();
        never_a_tenant(&probe_idle(&db).await, a);

        // drop
        {
            let mut tx = begin_tenant(&db, a).await.unwrap();
            probe(tx.conn()).await;
        }
        never_a_tenant(&probe_idle(&db).await, a);

        // panic in a task holding the tx
        let db2 = db.clone();
        let r = tokio::spawn(async move {
            let mut tx = begin_tenant(&db2, a).await.unwrap();
            probe(tx.conn()).await;
            panic!("boom");
        })
        .await;
        assert!(r.unwrap_err().is_panic());
        never_a_tenant(&probe_idle(&db).await, a);

        // platform tx: the marker is transaction-scoped too
        let mut ptx = begin_platform(&db).await.unwrap();
        let p = probe(ptx.conn()).await;
        assert_eq!(p.tenant.as_deref(), Some(""));
        assert_eq!(p.platform.as_deref(), Some("on"));
        ptx.commit().await.unwrap();
        never_a_tenant(&probe_idle(&db).await, a);
        db.close().await;
    }
}

#[tokio::test]
async fn fresh_session_reads_null_so_platform_must_bind_empty_explicitly() {
    let db = db(1, Binding::Pipelined).await;
    if direct() {
        // Never-touched session: the placeholder does not exist, current_setting(.., true) is NULL,
        // which matches neither tenant_isolation nor admin_bypass (zero rows).
        assert_eq!(probe_idle(&db).await.tenant, None);
    }
    let mut ptx = begin_platform(&db).await.unwrap();
    assert_eq!(probe(ptx.conn()).await.tenant.as_deref(), Some(""));
    ptx.commit().await.unwrap();
    // After any transaction-scoped binding the session reads '' (not NULL) forever: even
    // DISCARD ALL does not remove a custom placeholder.
    if direct() {
        let mut conn = db.raw_pool().acquire().await.unwrap();
        sqlx::query("DISCARD ALL")
            .execute(&mut *conn)
            .await
            .unwrap();
        assert_eq!(
            probe_with(&mut conn, false).await.tenant.as_deref(),
            Some("")
        );
        conn.close().await.unwrap(); // DISCARD ALL desynced sqlx's statement cache: do not pool it
    }
    db.close().await;
}

/// The finding that matters most: an unbound statement is NOT harmless under the reference
/// policy. On a recycled connection it reads '' and admin_bypass admits every tenant's rows.
/// The typed API makes such a statement unwritable outside this crate; the hardened
/// PlatformMarker policy makes it fail closed even inside.
#[tokio::test]
async fn unbound_statement_fails_open_under_reference_policy_and_closed_under_marker() {
    if !direct() {
        return; // backend history is not controllable through PgBouncer
    }
    let db = db_role(1).await;
    let reference = def("ub_ref");
    let marker = def("ub_mark");
    let role = def("ub_role");
    let (a, b) = (TenantId::new_random(), TenantId::new_random());
    // Fresh session: nothing has bound yet on a brand-new pool.
    let fresh = Db::connect(
        &url(),
        DbOptions {
            max_connections: 1,
            ..DbOptions::default()
        },
    )
    .await
    .unwrap();
    create(&db, &reference, BypassPolicy::ReferenceEmptySetting).await;
    create(&db, &marker, BypassPolicy::PlatformMarker).await;
    create(&db, &role, BypassPolicy::PlatformRole).await;
    for d in [&reference, &marker, &role] {
        seed(&db, d, a, 2).await;
        seed(&db, d, b, 3).await;
    }
    // Fresh session (NULL): no policy admits anything.
    assert_eq!(count_unbound(&fresh, &reference).await, 0);
    assert_eq!(count_unbound(&fresh, &marker).await, 0);
    assert_eq!(count_unbound(&fresh, &role).await, 0);
    // Recycled session ('' after the seeding transactions): reference fails OPEN.
    assert_eq!(
        count_unbound(&db, &reference).await,
        5,
        "reference admin_bypass admits everything"
    );
    assert_eq!(
        count_unbound(&db, &marker).await,
        0,
        "marker policy fails closed"
    );
    assert_eq!(
        count_unbound(&db, &role).await,
        0,
        "role-split policy fails closed"
    );
    fresh.close().await;
    db.close().await;
}

#[tokio::test]
async fn force_rls_is_what_applies_the_policies_to_the_table_owner() {
    let db = db(2, Binding::Pipelined).await;
    let d = def("force");
    create(&db, &d, BypassPolicy::ReferenceEmptySetting).await;
    let (a, b) = (TenantId::new_random(), TenantId::new_random());
    seed(&db, &d, a, 2).await;
    seed(&db, &d, b, 3).await;

    let mut ptx = begin_platform(&db).await.unwrap();
    let conn = ptx.conn();
    let (sup, bypass): (bool, bool) =
        sqlx::query_as("SELECT rolsuper, rolbypassrls FROM pg_roles WHERE rolname = current_user")
            .fetch_one(&mut *conn)
            .await
            .unwrap();
    assert!(!sup && !bypass, "the app role must be a plain role");
    let (rls, force, owner): (bool, bool, bool) = sqlx::query_as(
        "SELECT relrowsecurity, relforcerowsecurity, pg_get_userbyid(relowner) = current_user \
         FROM pg_class WHERE oid = $1::regclass",
    )
    .bind(d.table().quoted())
    .fetch_one(&mut *conn)
    .await
    .unwrap();
    assert!(
        rls && force && owner,
        "rls={rls} force={force} owner={owner}"
    );
    let policies: Vec<(String, String, Option<String>)> = sqlx::query_as(
        "SELECT policyname::text, cmd::text, with_check FROM pg_policies \
         WHERE tablename = $1 ORDER BY policyname",
    )
    .bind(d.table().as_str())
    .fetch_all(&mut *conn)
    .await
    .unwrap();
    assert_eq!(policies.len(), 2, "{policies:?}");
    assert_eq!(policies[0].0, "admin_bypass");
    assert_eq!(policies[1].0, "tenant_isolation");
    assert_eq!(policies[1].1, "ALL");
    assert!(
        policies[1].2.is_some(),
        "tenant_isolation needs an explicit WITH CHECK"
    );

    // Control: without FORCE the owner is exempt and an RLS-only read as tenant A returns B's
    // rows too. (`query()` would still return 2: its explicit tenant predicate is a second,
    // independent filter. RLS-only is used here to isolate what FORCE does.)
    let sql = format!(
        "ALTER TABLE {} NO FORCE ROW LEVEL SECURITY",
        d.table().quoted()
    );
    sqlx::query(sqlx::AssertSqlSafe(sql))
        .execute(&mut *conn)
        .await
        .unwrap();
    ptx.commit().await.unwrap();
    let req = QueryRequest::default();
    let mut tx = begin_tenant(&db, a).await.unwrap();
    assert_eq!(
        crate::query::run_query(tx.conn(), &d, &req, None)
            .await
            .unwrap()
            .total,
        5
    );
    assert_eq!(query(&mut tx, &d, &req).await.unwrap().total, 2);
    tx.commit().await.unwrap();

    let mut ptx = begin_platform(&db).await.unwrap();
    let sql = format!(
        "ALTER TABLE ONLY {} FORCE ROW LEVEL SECURITY",
        d.table().quoted()
    );
    sqlx::query(sqlx::AssertSqlSafe(sql))
        .execute(ptx.conn())
        .await
        .unwrap();
    ptx.commit().await.unwrap();
    let mut tx = begin_tenant(&db, a).await.unwrap();
    assert_eq!(
        crate::query::run_query(tx.conn(), &d, &req, None)
            .await
            .unwrap()
            .total,
        2
    );
    tx.commit().await.unwrap();
    db.close().await;
}

#[tokio::test]
async fn with_check_blocks_cross_tenant_writes_even_with_raw_sql_inside_a_tenant_tx() {
    let db = db(2, Binding::Pipelined).await;
    let d = def("wchk");
    create(&db, &d, BypassPolicy::ReferenceEmptySetting).await;
    let (a, b) = (TenantId::new_random(), TenantId::new_random());
    seed(&db, &d, a, 2).await;
    seed(&db, &d, b, 3).await;
    let t = d.table().quoted();

    async fn sqlstate(tx: &mut crate::TenantTx, sql: String, bind: String) -> Option<String> {
        let err = sqlx::query(sqlx::AssertSqlSafe(sql))
            .bind(bind)
            .execute(tx.conn())
            .await
            .err()?;
        err.as_database_error()
            .and_then(|e| e.code())
            .map(|c| c.into_owned())
    }

    // INSERT a row for B while bound to A.
    let mut tx = begin_tenant(&db, a).await.unwrap();
    let code = sqlstate(
        &mut tx,
        format!("INSERT INTO {t} (id, tenant_id, created_at, updated_at) VALUES (gen_random_uuid()::text, $1, now(), now())"),
        b.to_string(),
    )
    .await;
    assert_eq!(
        code.as_deref(),
        Some("42501"),
        "new row violates row-level security policy"
    );
    tx.rollback().await.unwrap();

    // UPDATE an A row into B.
    let mut tx = begin_tenant(&db, a).await.unwrap();
    let code = sqlstate(
        &mut tx,
        format!("UPDATE {t} SET tenant_id = $1"),
        b.to_string(),
    )
    .await;
    assert_eq!(code.as_deref(), Some("42501"));
    tx.rollback().await.unwrap();

    // Unfiltered UPDATE / DELETE only reach A's rows.
    let mut tx = begin_tenant(&db, a).await.unwrap();
    let upd = sqlx::query(sqlx::AssertSqlSafe(format!("UPDATE {t} SET qty = -1")))
        .execute(tx.conn())
        .await
        .unwrap();
    assert_eq!(upd.rows_affected(), 2);
    let del = sqlx::query(sqlx::AssertSqlSafe(format!("DELETE FROM {t}")))
        .execute(tx.conn())
        .await
        .unwrap();
    assert_eq!(del.rows_affected(), 2);
    tx.commit().await.unwrap();
    let mut tx = begin_tenant(&db, b).await.unwrap();
    let page = query(&mut tx, &d, &QueryRequest::default()).await.unwrap();
    assert_eq!(page.total, 3);
    assert!(
        page.records
            .iter()
            .all(|r| r.values["qty"] != Value::Int(-1))
    );
    tx.commit().await.unwrap();
    db.close().await;
}

#[tokio::test]
async fn cancellation_mid_query_leaves_no_binding() {
    let db = db(1, Binding::Pipelined).await;
    let d = def("cxl");
    create(&db, &d, BypassPolicy::ReferenceEmptySetting).await;
    let (a, b) = (TenantId::new_random(), TenantId::new_random());
    seed(&db, &d, b, 2).await;
    let started = Instant::now();
    let r = tokio::time::timeout(Duration::from_millis(100), async {
        let mut tx = begin_tenant(&db, a).await.unwrap();
        insert(&mut tx, &d, &[("title", "cancelled".into())])
            .await
            .unwrap();
        sqlx::query("SELECT pg_sleep(2)")
            .execute(tx.conn())
            .await
            .unwrap();
        tx.commit().await.unwrap();
    })
    .await;
    assert!(r.is_err());
    // The pool either drains the in-flight query or discards the connection; either way the
    // next transaction is clean.
    let mut tx = begin_tenant(&db, b).await.unwrap();
    let p = probe(tx.conn()).await;
    assert_eq!(p.tenant, Some(b.to_string()));
    assert_eq!(
        query(&mut tx, &d, &QueryRequest::default())
            .await
            .unwrap()
            .total,
        2
    );
    tx.commit().await.unwrap();
    never_a_tenant(&probe_idle(&db).await, a);
    let mut tx = begin_tenant(&db, a).await.unwrap();
    assert_eq!(
        query(&mut tx, &d, &QueryRequest::default())
            .await
            .unwrap()
            .total,
        0
    );
    tx.commit().await.unwrap();
    eprintln!("cancellation recovery took {:?}", started.elapsed());
    db.close().await;
}

/// Documentary: why the binding must be transaction-scoped. A session-level SET survives
/// COMMIT and is inherited by whatever runs next on that backend (with PgBouncer in
/// transaction mode: by another client). The reference's platform path uses exactly such a
/// session SET (to ''); this crate never issues one.
#[tokio::test]
async fn a_session_level_set_would_outlive_the_transaction() {
    if !direct() {
        return;
    }
    let db = db(1, Binding::Pipelined).await;
    let (a, b) = (TenantId::new_random(), TenantId::new_random());
    {
        let mut conn = db.raw_pool().acquire().await.unwrap();
        let sql = format!("SET app.current_tenant_id = '{a}'");
        sqlx::query(sqlx::AssertSqlSafe(sql))
            .execute(&mut *conn)
            .await
            .unwrap();
    }
    assert_eq!(
        probe_idle(&db).await.tenant,
        Some(a.to_string()),
        "session SET leaked"
    );
    // A TenantTx still binds its own tenant inside the transaction...
    let mut tx = begin_tenant(&db, b).await.unwrap();
    assert_eq!(probe(tx.conn()).await.tenant, Some(b.to_string()));
    tx.commit().await.unwrap();
    // ...but the session value comes back afterwards.
    assert_eq!(probe_idle(&db).await.tenant, Some(a.to_string()));
    db.close().await; // discard the poisoned connection
}

/// The reference policy pair is `tenant_isolation OR admin_bypass`; the OR cannot become an
/// index condition, so an RLS-only tenant read scans every tenant's rows even with the
/// `(tenant_id, created_at, id)` index present. Either fix makes the index usable: the explicit
/// `tenant_id = $n` predicate `query()` adds, or the role-split policy (one policy only).
#[tokio::test]
async fn tenant_reads_can_use_the_tenant_index() {
    let db = db_role(2).await;
    let reference = def("ix_ref");
    let role = def("ix_role");
    create(&db, &reference, BypassPolicy::ReferenceEmptySetting).await;
    create(&db, &role, BypassPolicy::PlatformRole).await;
    let t = TenantId::new_random();
    let req = QueryRequest::default();

    async fn plan(
        db: &Db,
        t: TenantId,
        d: &CollectionDef,
        req: &QueryRequest,
        predicate: bool,
    ) -> String {
        use sea_query::PostgresQueryBuilder;
        use sea_query_sqlx::SqlxBinder;
        let mut tx = begin_tenant(db, t).await.unwrap();
        // Make a sequential scan maximally unattractive: it is chosen only if nothing else fits.
        sqlx::query("SET LOCAL enable_seqscan = off")
            .execute(tx.conn())
            .await
            .unwrap();
        let (sql, values) = crate::query::build_select(d, req, predicate.then_some(t))
            .unwrap()
            .build_sqlx(PostgresQueryBuilder);
        let rows: Vec<String> = sqlx::query_scalar_with(
            sqlx::AssertSqlSafe(format!("EXPLAIN (COSTS OFF) {sql}")),
            values,
        )
        .fetch_all(tx.conn())
        .await
        .unwrap();
        tx.rollback().await.unwrap();
        rows.join("\n")
    }

    let rls_only_ref = plan(&db, t, &reference, &req, false).await;
    assert!(
        rls_only_ref.contains("Seq Scan"),
        "reference RLS-only read:\n{rls_only_ref}"
    );
    let with_pred_ref = plan(&db, t, &reference, &req, true).await;
    assert!(
        !with_pred_ref.contains("Seq Scan"),
        "reference + predicate:\n{with_pred_ref}"
    );
    let rls_only_role = plan(&db, t, &role, &req, false).await;
    assert!(
        !rls_only_role.contains("Seq Scan"),
        "role-split RLS-only read:\n{rls_only_role}"
    );
    eprintln!(
        "reference, RLS only:\n{rls_only_ref}\nreference + predicate:\n{with_pred_ref}\nrole split, RLS only:\n{rls_only_role}"
    );
    db.close().await;
}

// ---------------------------------------------------------------------------------------------
// Benchmark: per-transaction cost of the tenant binding.
// Run: cargo test --release -p kn-db --lib bench_ -- --ignored --nocapture
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug)]
enum Variant {
    /// BEGIN; SELECT 1; COMMIT — no binding (baseline).
    Raw,
    /// begin_tenant (pipelined BEGIN + set_config); SELECT 1; COMMIT.
    TenantPipelined,
    /// begin_tenant (BEGIN, then parameterized set_config); SELECT 1; COMMIT.
    TenantParameterized,
    /// begin_platform; SELECT 1; COMMIT.
    Platform,
}

fn pct(sorted: &[Duration], p: f64) -> Duration {
    let idx = ((sorted.len() as f64 - 1.0) * p).round() as usize;
    sorted[idx]
}

fn us(d: Duration) -> f64 {
    d.as_secs_f64() * 1e6
}

async fn one_tx(v: Variant, pipelined: &Db, param: &Db, t: TenantId) {
    match v {
        Variant::Raw => {
            let mut tx = pipelined.raw_pool().begin().await.unwrap();
            sqlx::query("SELECT 1").execute(&mut *tx).await.unwrap();
            tx.commit().await.unwrap();
        }
        Variant::TenantPipelined | Variant::TenantParameterized => {
            let db = if matches!(v, Variant::TenantPipelined) {
                pipelined
            } else {
                param
            };
            let mut tx = begin_tenant(db, t).await.unwrap();
            sqlx::query("SELECT 1").execute(tx.conn()).await.unwrap();
            tx.commit().await.unwrap();
        }
        Variant::Platform => {
            let mut tx = begin_platform(pipelined).await.unwrap();
            sqlx::query("SELECT 1").execute(tx.conn()).await.unwrap();
            tx.commit().await.unwrap();
        }
    }
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "benchmark; run in release with --ignored"]
async fn bench_binding_overhead() {
    let n: usize = std::env::var("KN_BENCH_N")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(10_000);
    // KN_BENCH_DATABASE_URL lets the run bypass docker's userland port proxy (container IP).
    let bench_url = std::env::var("KN_BENCH_DATABASE_URL").unwrap_or_else(|_| url());
    let pipelined = db_opts(&bench_url, 1, Binding::Pipelined, Some("kn_platform")).await;
    let param = db_opts(&bench_url, 1, Binding::Parameterized, None).await;
    let t = TenantId::new_random();
    let variants = [
        Variant::Raw,
        Variant::TenantPipelined,
        Variant::TenantParameterized,
        Variant::Platform,
    ];
    // Warm-up (connections, prepared statements, plan caches).
    for v in variants {
        for _ in 0..1_000 {
            one_tx(v, &pipelined, &param, t).await;
        }
    }
    // Interleave in blocks of 500 so drift hits every variant equally.
    let block = 500.min(n);
    let mut samples: Vec<Vec<Duration>> = vec![Vec::with_capacity(n); variants.len()];
    while samples[0].len() < n {
        for (i, v) in variants.iter().enumerate() {
            for _ in 0..block {
                let start = Instant::now();
                one_tx(*v, &pipelined, &param, t).await;
                samples[i].push(start.elapsed());
            }
        }
    }

    // Realistic tenant reads: page 3 of 20 + COUNT from a 10k-row table holding 5 tenants
    // (2k rows each), under each policy shape, with and without the explicit tenant predicate.
    let tenants: Vec<TenantId> = (0..5).map(|_| TenantId::new_random()).collect();
    let mut page_rows: Vec<(String, Vec<Duration>)> = Vec::new();
    for (label, bypass, predicate) in [
        (
            "page read, reference policies, RLS only",
            BypassPolicy::ReferenceEmptySetting,
            false,
        ),
        (
            "page read, reference policies + tenant predicate (kn_db::query)",
            BypassPolicy::ReferenceEmptySetting,
            true,
        ),
        (
            "page read, role-split policy, RLS only",
            BypassPolicy::PlatformRole,
            false,
        ),
        (
            "page read, role-split policy + tenant predicate",
            BypassPolicy::PlatformRole,
            true,
        ),
    ] {
        let d = def("bench");
        create(&pipelined, &d, bypass).await;
        for tt in &tenants {
            seed(&pipelined, &d, *tt, 2_000).await;
        }
        let mut ptx = begin_platform(&pipelined).await.unwrap();
        let sql = format!("ANALYZE {}", d.table().quoted());
        sqlx::query(sqlx::AssertSqlSafe(sql))
            .execute(ptx.conn())
            .await
            .unwrap();
        ptx.commit().await.unwrap();
        let req = QueryRequest {
            page: Pagination::from_http(Some(3), Some(20)),
            ..Default::default()
        };
        let mut samples = Vec::with_capacity(n / 5);
        for i in 0..(n / 5 + 200) {
            let t = tenants[i % 5];
            let start = Instant::now();
            let mut tx = begin_tenant(&pipelined, t).await.unwrap();
            let p = crate::query::run_query(tx.conn(), &d, &req, predicate.then_some(t))
                .await
                .unwrap();
            tx.commit().await.unwrap();
            if i >= 200 {
                samples.push(start.elapsed());
            }
            assert_eq!(p.total, 2_000);
            assert_eq!(p.records.len(), 20);
        }
        samples.sort();
        page_rows.push((label.to_owned(), samples));
    }

    let mut out = String::new();
    out.push_str(&format!(
        "binding overhead, {n} sequential tx per variant, 1 connection, {}\n",
        if direct() { "direct" } else { "via PgBouncer" }
    ));
    out.push_str("| variant | p50 µs | p99 µs | mean µs | p50 over raw µs | p99 over raw µs |\n|---|---|---|---|---|---|\n");
    let mut sorted_all = Vec::new();
    for s in &mut samples {
        s.sort();
        sorted_all.push(s.clone());
    }
    let (raw50, raw99) = (pct(&sorted_all[0], 0.50), pct(&sorted_all[0], 0.99));
    for (i, v) in variants.iter().enumerate() {
        let s = &sorted_all[i];
        let mean = s.iter().sum::<Duration>() / s.len() as u32;
        out.push_str(&format!(
            "| {v:?} | {:.1} | {:.1} | {:.1} | {:+.1} | {:+.1} |\n",
            us(pct(s, 0.50)),
            us(pct(s, 0.99)),
            us(mean),
            us(pct(s, 0.50)) - us(raw50),
            us(pct(s, 0.99)) - us(raw99),
        ));
    }
    out.push_str(
        "\nwhole tenant transaction: begin_tenant + SELECT page + SELECT COUNT + COMMIT\n",
    );
    out.push_str("| read | n | p50 µs | p99 µs |\n|---|---|---|---|\n");
    for (label, samples) in &page_rows {
        out.push_str(&format!(
            "| {label} | {} | {:.1} | {:.1} |\n",
            samples.len(),
            us(pct(samples, 0.50)),
            us(pct(samples, 0.99)),
        ));
    }
    println!("{out}");
    if let Ok(path) = std::env::var("KN_BENCH_OUT") {
        std::fs::write(path, &out).unwrap();
    }
    pipelined.close().await;
    param.close().await;
}
