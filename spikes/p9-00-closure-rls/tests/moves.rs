//! Spec §2.5 R7, R8, R11, R12: node moves against readers and writers, on `p9_correct`. Run with
//! `--test-threads=1`. The stress test is `#[ignore]`d (`run.sh` runs it; `P9_STRESS_SECS`, default
//! 600). They move T-bal's and T-skew's nodes: reload `p9_correct` before the other suites.

use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Result, bail, ensure};
use p9_closure_rls::data::{Dataset, random_record, read_tree};
use p9_closure_rls::db::{self, NodeBinding};
use p9_closure_rls::harness::{self, DB, fails_with, form, set_policy};
use p9_closure_rls::moves::{Moved, move_subtree_capped};
use p9_closure_rls::queries::{self, Order, Pred, Set};
use p9_closure_rls::schema::records_table;
use p9_closure_rls::tree::Tree;
use rand::Rng;
use rand::seq::IndexedRandom;
use sqlx::{AssertSqlSafe, PgConnection, PgPool};
use uuid::Uuid;

async fn setup(max: u32) -> Result<(Dataset, PgPool)> {
    let ds = Dataset::read(DB)?;
    set_policy(&ds, Some(form()), false).await?;
    let bouncer = std::env::var("P9_BOUNCER").is_ok_and(|v| v == "1");
    Ok((ds, db::app_pool(DB, bouncer, max).await?))
}

async fn tree_of(tenant: Uuid) -> Result<Tree> {
    let mut admin = db::admin(DB).await?;
    read_tree(&mut admin, tenant).await
}

/// A record with a new v7 id: R11 commits its inserts, so a seeded id would collide on a second
/// run over the same data (run.sh runs the moves direct, then through PgBouncer).
fn fresh(mut rec: queries::NewRecord) -> queries::NewRecord {
    rec.id = Uuid::now_v7();
    rec
}

async fn do_move(conn: &mut PgConnection, t: Uuid, s: Uuid, q: Uuid) -> Result<Moved> {
    do_move_capped(conn, t, s, q, None).await
}

async fn do_move_capped(
    conn: &mut PgConnection,
    t: Uuid,
    s: Uuid,
    q: Uuid,
    cap: Option<i32>,
) -> Result<Moved> {
    db::begin(conn, t, NodeBinding::Node(t), false).await?;
    match move_subtree_capped(conn, t, s, q, cap).await {
        Ok(m) => {
            db::commit(conn).await?;
            Ok(m)
        }
        Err(e) => {
            db::rollback(conn).await?;
            Err(e)
        }
    }
}

/// R7's reader check at `node`, in one `begin_tenant_read` snapshot: the page and the count
/// agree, and every row is in the reach computed from the snapshot's own parent pointers.
async fn snapshot_check(conn: &mut PgConnection, t: Uuid, node: Uuid) -> Result<()> {
    db::begin(conn, t, NodeBinding::Node(node), true).await?;
    let r = snapshot_check_in(conn, t, node).await;
    db::rollback(conn).await?;
    r
}

async fn snapshot_check_in(conn: &mut PgConnection, t: Uuid, node: Uuid) -> Result<()> {
    let n: i64 = queries::count("", t, &None, &Pred::None)
        .build_query_scalar()
        .fetch_one(&mut *conn)
        .await?;
    let rows = queries::page("", t, Order::Default, &None, &Pred::None, 200, 0)
        .build()
        .fetch_all(&mut *conn)
        .await?;
    let ids: Vec<Uuid> = rows.iter().map(queries::row_id).collect();
    // The tree as this snapshot sees it (the app role reads org_node: tenant-scoped only).
    let parents: Vec<(Uuid, Option<Uuid>)> =
        sqlx::query_as("SELECT id, parent_id FROM org_node WHERE tenant_id = $1")
            .bind(t)
            .fetch_all(&mut *conn)
            .await?;
    let tree = Tree::from_parents(t, &parents);
    let idx = tree.index();
    let reach: Vec<Uuid> = tree
        .subtree(idx[&node])
        .into_iter()
        .map(|i| tree.ids[i])
        .collect();
    // The same snapshot, without the policy.
    sqlx::raw_sql("SET LOCAL ROLE kn_platform")
        .execute(&mut *conn)
        .await?;
    let table = records_table(t);
    let want: i64 = sqlx::query_scalar(AssertSqlSafe(format!(
        "SELECT count(*) FROM {table} WHERE org_node_id = ANY($1)"
    )))
    .bind(&reach)
    .fetch_one(&mut *conn)
    .await?;
    ensure!(
        n == want,
        "count {n} under the policy, {want} by the snapshot's parent pointers"
    );
    let outside: i64 = sqlx::query_scalar(AssertSqlSafe(format!(
        "SELECT count(*) FROM {table} WHERE id = ANY($1) AND NOT (org_node_id = ANY($2))"
    )))
    .bind(&ids)
    .bind(&reach)
    .fetch_one(&mut *conn)
    .await?;
    ensure!(outside == 0, "{outside} rows outside the snapshot's reach");
    ensure!(
        ids.len() as i64 == n.min(200),
        "page {} rows, count {n}",
        ids.len()
    );
    Ok(())
}

/// Two depth-1 nodes P, Q of T-skew and a child S of P with records below it.
async fn pick_move(t: Uuid) -> Result<(Uuid, Uuid, Uuid)> {
    let tree = tree_of(t).await?;
    let mut d1: Vec<usize> = tree.children[0].clone();
    d1.sort_by_key(|&c| std::cmp::Reverse(tree.subtree(c).len()));
    let p = d1[0];
    let q = d1[1];
    let s = *tree.children[p]
        .iter()
        .max_by_key(|&&c| tree.subtree(c).len())
        .unwrap();
    Ok((tree.ids[s], tree.ids[p], tree.ids[q]))
}

#[tokio::test]
async fn move_is_atomic_to_readers() -> Result<()> {
    let (ds, pool) = setup(8).await?;
    let t = ds.tenant("T-skew").id;
    let (s, p, q) = pick_move(t).await?;
    let stop = Arc::new(AtomicBool::new(false));
    let checks = Arc::new(AtomicUsize::new(0));
    let mut readers = Vec::new();
    for node in [t, p, q, s] {
        let pool = pool.clone();
        let stop = stop.clone();
        let checks = checks.clone();
        readers.push(tokio::spawn(async move {
            let mut conn = pool.acquire().await?;
            while !stop.load(Ordering::Relaxed) {
                snapshot_check(&mut conn, t, node).await?;
                checks.fetch_add(1, Ordering::Relaxed);
            }
            anyhow::Ok(())
        }));
    }
    let mut conn = pool.acquire().await?;
    for i in 0..200 {
        let (from, to) = if i % 2 == 0 { (p, q) } else { (q, p) };
        let _ = from;
        ensure!(do_move(&mut conn, t, s, to).await? == Moved::Done);
    }
    stop.store(true, Ordering::Relaxed);
    for r in readers {
        r.await??;
    }
    eprintln!(
        "R7: 200 moves, {} snapshot checks",
        checks.load(Ordering::Relaxed)
    );
    check_closure(t).await
}

/// The closure equals the transitive closure of the parent pointers, depths included; every
/// node has its depth-0 row; no cycle.
async fn check_closure(t: Uuid) -> Result<()> {
    let mut admin = db::admin(DB).await?;
    let tree = read_tree(&mut admin, t).await?; // panics on a cycle or an unreachable node
    let rows: Vec<(Uuid, Uuid, i16)> = sqlx::query_as(
        "SELECT ancestor_id, descendant_id, depth FROM org_node_closure WHERE tenant_id = $1",
    )
    .bind(t)
    .fetch_all(&mut admin)
    .await?;
    let got: HashSet<(Uuid, Uuid, i16)> = rows.into_iter().collect();
    let want: HashSet<(Uuid, Uuid, i16)> = tree
        .closure()
        .into_iter()
        .map(|(a, d, k)| (tree.ids[a], tree.ids[d], k as i16))
        .collect();
    ensure!(
        got.len() == want.len() && got == want,
        "closure {} rows, parent pointers give {}",
        got.len(),
        want.len()
    );
    ensure!(
        tree.ids.iter().all(|n| got.contains(&(*n, *n, 0))),
        "a node without its depth-0 row"
    );
    Ok(())
}

/// The stress's depth cap: T-bal's own depth 8 plus room to drift, as slice 01's
/// `quota.max-tree-depth` will bound a real tree.
const MAX_DEPTH: i32 = 12;

#[tokio::test]
#[ignore = "10 minutes; run.sh runs it"]
async fn stress_keeps_closure_exact() -> Result<()> {
    let secs: u64 = std::env::var("P9_STRESS_SECS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(600);
    let (ds, pool) = setup(16).await?;
    let t = ds.tenant("T-bal").id;
    let ids: Arc<Vec<Uuid>> = Arc::new(tree_of(t).await?.ids);
    let words = Arc::new(ds.words.clone());
    let stop = Arc::new(AtomicBool::new(false));
    let (moves, cycles, reads, writes, refused) = (
        Arc::new(AtomicUsize::new(0)),
        Arc::new(AtomicUsize::new(0)),
        Arc::new(AtomicUsize::new(0)),
        Arc::new(AtomicUsize::new(0)),
        Arc::new(AtomicUsize::new(0)),
    );
    let too_deep = Arc::new(AtomicUsize::new(0));
    let mut tasks = Vec::new();
    for m in 0..4u64 {
        let (pool, stop, ids, moves, cycles, too_deep) = (
            pool.clone(),
            stop.clone(),
            ids.clone(),
            moves.clone(),
            cycles.clone(),
            too_deep.clone(),
        );
        tasks.push(tokio::spawn(async move {
            let mut rng = harness::rng(1000 + m);
            let mut conn = pool.acquire().await?;
            while !stop.load(Ordering::Relaxed) {
                let s = *ids[1..].choose(&mut rng).unwrap();
                let q = *ids.choose(&mut rng).unwrap();
                if s == q {
                    continue;
                }
                match do_move_capped(&mut conn, t, s, q, Some(MAX_DEPTH)).await? {
                    Moved::Done => moves.fetch_add(1, Ordering::Relaxed),
                    Moved::Cycle => cycles.fetch_add(1, Ordering::Relaxed),
                    Moved::TooDeep => too_deep.fetch_add(1, Ordering::Relaxed),
                };
            }
            anyhow::Ok(())
        }));
    }
    for r in 0..8u64 {
        let (pool, stop, ids, reads) = (pool.clone(), stop.clone(), ids.clone(), reads.clone());
        tasks.push(tokio::spawn(async move {
            let mut rng = harness::rng(2000 + r);
            let mut conn = pool.acquire().await?;
            while !stop.load(Ordering::Relaxed) {
                // A third at depth-1/2 nodes (large reaches), the rest anywhere.
                let node = if rng.random_bool(0.3) {
                    ids[1 + rng.random_range(0..12)]
                } else {
                    *ids.choose(&mut rng).unwrap()
                };
                snapshot_check(&mut conn, t, node).await?;
                reads.fetch_add(1, Ordering::Relaxed);
            }
            anyhow::Ok(())
        }));
    }
    for w in 0..4u64 {
        let (pool, stop, ids, words, writes, refused) = (
            pool.clone(),
            stop.clone(),
            ids.clone(),
            words.clone(),
            writes.clone(),
            refused.clone(),
        );
        tasks.push(tokio::spawn(async move {
            let mut rng = harness::rng(3000 + w);
            let mut conn = pool.acquire().await?;
            while !stop.load(Ordering::Relaxed) {
                let a = *ids.choose(&mut rng).unwrap();
                db::begin(&mut conn, t, NodeBinding::Node(a), false).await?;
                let reach = queries::reach_ids(&mut conn, t, a, 100_000).await?;
                let x = *reach.choose(&mut rng).unwrap();
                let rec = random_record(&mut rng, &words, x);
                match queries::insert(t, &rec).build().fetch_all(&mut *conn).await {
                    Ok(_) => {
                        db::commit(&mut conn).await?;
                        writes.fetch_add(1, Ordering::Relaxed);
                    }
                    Err(e) if db::sqlstate_of(&e).as_deref() == Some("42501") => {
                        // A move took x out of a's reach between the two statements.
                        db::rollback(&mut conn).await?;
                        refused.fetch_add(1, Ordering::Relaxed);
                    }
                    Err(e) => bail!(e),
                }
            }
            anyhow::Ok(())
        }));
    }
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(secs) {
        tokio::time::sleep(Duration::from_secs(5)).await;
        if tasks.iter().any(|t| t.is_finished()) {
            break;
        }
    }
    stop.store(true, Ordering::Relaxed);
    for task in tasks {
        task.await??;
    }
    let moved = moves.load(Ordering::Relaxed);
    eprintln!(
        "R8: {:.0?}, {moved} moves, {} cycles refused, {} refused deeper than {MAX_DEPTH}, {} snapshot checks, {} inserts, {} inserts refused by a move",
        start.elapsed(),
        cycles.load(Ordering::Relaxed),
        too_deep.load(Ordering::Relaxed),
        reads.load(Ordering::Relaxed),
        writes.load(Ordering::Relaxed),
        refused.load(Ordering::Relaxed)
    );
    check_closure(t).await?;
    let deepest = *tree_of(t).await?.depth.iter().max().unwrap();
    ensure!(deepest as i32 <= MAX_DEPTH, "a node at depth {deepest}");
    if secs >= 600 {
        ensure!(moved >= 10_000, "only {moved} moves");
    }
    Ok(())
}

/// A leaf X under P (a depth-1 node of T-skew), and the depth-1 node Q it moves to.
async fn leaf_under(t: Uuid) -> Result<(Uuid, Uuid, Uuid)> {
    let tree = tree_of(t).await?;
    let mut d1: Vec<usize> = tree.children[0].clone();
    d1.sort_by_key(|&c| std::cmp::Reverse(tree.subtree(c).len()));
    let p = d1[0];
    let x = *tree
        .subtree(p)
        .iter()
        .find(|&&n| tree.children[n].is_empty())
        .unwrap();
    Ok((tree.ids[x], tree.ids[p], tree.ids[d1[1]]))
}

#[tokio::test]
async fn move_against_write_both_orders() -> Result<()> {
    let (ds, pool) = setup(2).await?;
    let t = ds.tenant("T-skew").id;
    let (x, a, q) = leaf_under(t).await?;
    let mut w = pool.acquire().await?;
    let mut m = pool.acquire().await?;
    let mut rng = harness::rng(11);
    // Order 1: the move commits, then the writer at A inserts at X: refused.
    db::begin(&mut w, t, NodeBinding::Node(a), false).await?;
    ensure!(do_move(&mut m, t, x, q).await? == Moved::Done);
    let rec = fresh(random_record(&mut rng, &ds.words, x));
    let code = fails_with(queries::insert(t, &rec).build().fetch_all(&mut *w)).await?;
    ensure!(code == "42501", "insert after the move: {code}");
    db::rollback(&mut w).await?;
    ensure!(do_move(&mut m, t, x, a).await? == Moved::Done); // back under A
    // Order 2: the insert commits first, then the move: the insert stands at X, out of A's reach.
    db::begin(&mut w, t, NodeBinding::Node(a), false).await?;
    let rec = fresh(random_record(&mut rng, &ds.words, x));
    queries::insert(t, &rec).build().fetch_all(&mut *w).await?;
    db::commit(&mut w).await?;
    ensure!(do_move(&mut m, t, x, q).await? == Moved::Done);
    db::begin(&mut w, t, NodeBinding::Node(a), false).await?;
    let seen = queries::get("", t, rec.id, &Pred::None)
        .build()
        .fetch_all(&mut *w)
        .await?;
    db::rollback(&mut w).await?;
    ensure!(
        seen.is_empty(),
        "the record moved out of A's reach with its node"
    );
    db::begin(&mut w, t, NodeBinding::Node(q), false).await?;
    let seen = queries::get("", t, rec.id, &Pred::None)
        .build()
        .fetch_all(&mut *w)
        .await?;
    db::rollback(&mut w).await?;
    ensure!(seen.len() == 1, "the record is at X, now under Q");
    // Order 2b: the insert passes its check before the move commits and commits after it: the
    // same outcome as "write, then move".
    ensure!(do_move(&mut m, t, x, a).await? == Moved::Done);
    db::begin(&mut w, t, NodeBinding::Node(a), false).await?;
    let rec = fresh(random_record(&mut rng, &ds.words, x));
    queries::insert(t, &rec).build().fetch_all(&mut *w).await?;
    ensure!(do_move(&mut m, t, x, q).await? == Moved::Done);
    db::commit(&mut w).await?;
    db::begin(&mut w, t, NodeBinding::Node(q), false).await?;
    let seen = queries::get("", t, rec.id, &Pred::None)
        .build()
        .fetch_all(&mut *w)
        .await?;
    db::rollback(&mut w).await?;
    ensure!(seen.len() == 1, "2b: the record is at X under Q");
    ensure!(do_move(&mut m, t, x, a).await? == Moved::Done);
    check_closure(t).await
}

#[tokio::test]
async fn concurrent_update_rechecks_reach() -> Result<()> {
    let (ds, pool) = setup(2).await?;
    let t = ds.tenant("T-bal").id;
    let tree = tree_of(t).await?;
    let a = tree.children[0][0];
    let b = tree.children[0][1];
    let (a_id, b_id) = (tree.ids[a], tree.ids[b]);
    let reach_a: Vec<Uuid> = tree.subtree(a).into_iter().map(|i| tree.ids[i]).collect();
    let mut admin = db::admin(DB).await?;
    let rs: Vec<Uuid> = sqlx::query_scalar(AssertSqlSafe(format!(
        "SELECT id FROM {} WHERE org_node_id = ANY($1) LIMIT 2",
        records_table(t)
    )))
    .bind(&reach_a)
    .fetch_all(&mut admin)
    .await?;
    for (r, cfg) in rs.into_iter().zip([harness::Cfg::P, harness::Cfg::PA2]) {
        let mut t1 = pool.acquire().await?.detach();
        let mut t2 = pool.acquire().await?;
        // T2's reach holds both: root. It moves r to B's node and holds the row.
        db::begin(&mut t2, t, NodeBinding::Node(t), false).await?;
        let moved = queries::update(
            t,
            r,
            &Set::Node(b_id),
            "2026-01-01 00:00:00+00",
            &Pred::None,
        )
        .build()
        .fetch_all(&mut *t2)
        .await?;
        ensure!(moved.len() == 1);
        // T1 at A updates r: it waits for T2's row lock.
        db::begin(&mut t1, t, NodeBinding::Node(a_id), false).await?;
        let p = harness::pred(&mut t1, cfg, t, a_id).await?;
        let h = tokio::spawn(async move {
            let rows = queries::update(
                t,
                r,
                &Set::Amount("9.99".into()),
                "2026-01-01 00:00:01+00",
                &p,
            )
            .build()
            .fetch_all(&mut t1)
            .await;
            let n = rows.map(|r| r.len());
            db::commit(&mut t1).await?;
            anyhow::Ok(n?)
        });
        tokio::time::sleep(Duration::from_millis(500)).await;
        ensure!(!h.is_finished(), "T1 did not wait for T2's row lock");
        db::commit(&mut t2).await?;
        let n = h.await??;
        ensure!(
            n == 0,
            "{cfg:?}: T1's update affected {n} rows after r left its reach"
        );
        let amount: String = sqlx::query_scalar(AssertSqlSafe(format!(
            "SELECT amount::text FROM {} WHERE id = $1",
            records_table(t)
        )))
        .bind(r)
        .fetch_one(&mut admin)
        .await?;
        ensure!(amount != "9.99", "T1's update was applied");
    }
    Ok(())
}
