//! Spec §2.5 R1–R6, R9, R10, R14–R16 on `p9_correct` (`run.sh` loads it). Run with
//! `--test-threads=1`: the tests replace the policy. `P9_BOUNCER=1` runs them through PgBouncer.

use anyhow::{Result, ensure};
use p9_closure_rls::data::Dataset;
use p9_closure_rls::db::{self, NodeBinding};
use p9_closure_rls::harness::{self, Cfg, DB, Oracle, check_reads, fails_with, form, set_policy};
use p9_closure_rls::queries::{self, Pred, Set};
use p9_closure_rls::schema::Fast;
use sqlx::pool::PoolConnection;
use sqlx::{AssertSqlSafe, Postgres};
use uuid::Uuid;

async fn setup() -> Result<(Dataset, PoolConnection<Postgres>)> {
    let ds = Dataset::read(DB)?;
    set_policy(&ds, Some(form()), false).await?;
    let bouncer = std::env::var("P9_BOUNCER").is_ok_and(|v| v == "1");
    let pool = db::app_pool(DB, bouncer, 1).await?;
    let conn = pool.acquire().await?;
    Ok((ds, conn))
}

#[tokio::test]
async fn sibling_never_visible() -> Result<()> {
    let (ds, mut conn) = setup().await?;
    for (i, label) in ["T-bal", "T-skew"].iter().enumerate() {
        let n = harness::sibling_never_visible(
            &mut conn,
            &ds,
            label,
            &[Cfg::P, Cfg::PA1, Cfg::PA2],
            100 + i as u64,
        )
        .await?;
        eprintln!("R1 {label}: {n} checks");
    }
    Ok(())
}

#[tokio::test]
async fn ancestor_not_visible_from_below() -> Result<()> {
    let (ds, mut conn) = setup().await?;
    for label in ["T-bal", "T-skew"] {
        let t = ds.tenant(label).id;
        let o = Oracle::read(t).await?;
        // Leaves whose parent holds records.
        let mut checked = 0;
        for leaf in o.tree.leaves().into_iter().take(2000) {
            let parent = o.tree.parent[leaf].unwrap();
            let pid = o.tree.ids[parent];
            let Some(above) = o.recs.iter().find(|r| r.node == pid) else {
                continue;
            };
            let lid = o.tree.ids[leaf];
            for cfg in [Cfg::P, Cfg::PA1, Cfg::PA2] {
                check_reads(&mut conn, &o, &ds.words, cfg, lid).await?;
                harness::begin(&mut conn, cfg, t, NodeBinding::Node(lid)).await?;
                let p = harness::pred(&mut conn, cfg, t, lid).await?;
                let rows = queries::get("", t, above.id, &p)
                    .build()
                    .fetch_all(&mut *conn)
                    .await?;
                ensure!(
                    rows.is_empty(),
                    "the parent's record is visible from the leaf"
                );
                let words: Vec<&str> = above.name.split(' ').collect();
                let q = queries::tsquery_text(&words[..2]);
                for s2 in [false, true] {
                    let scope = harness::search_scope(s2, cfg, false, &p);
                    let hits = queries::search("", t, &q, &scope)
                        .build()
                        .fetch_all(&mut *conn)
                        .await?;
                    ensure!(
                        hits.iter()
                            .all(|r| sqlx::Row::get::<Uuid, _>(r, 1) != above.id),
                        "the parent's record found by search"
                    );
                }
                db::rollback(&mut conn).await?;
            }
            checked += 1;
            if checked == 30 {
                break;
            }
        }
        ensure!(
            checked == 30,
            "{label}: only {checked} leaves under a parent with records"
        );
    }
    Ok(())
}

#[tokio::test]
async fn root_sees_the_tenant() -> Result<()> {
    let (ds, mut conn) = setup().await?;
    let (reach, _) = form();
    for fast in [Fast::F0, Fast::F1, Fast::F2] {
        set_policy(&ds, Some((reach, fast)), false).await?;
        for label in ["T-bal", "T-skew"] {
            let t = ds.tenant(label).id;
            let o = Oracle::read(t).await?;
            for cfg in [Cfg::P, Cfg::PA1, Cfg::PA2] {
                check_reads(&mut conn, &o, &ds.words, cfg, t).await?;
            }
        }
    }
    Ok(())
}

/// R3 for F2: the root role is taken at the root binding and only there, and a node binding runs
/// as the app role, under the reach policy.
#[tokio::test]
async fn root_role_only_at_root() -> Result<()> {
    let (ds, mut conn) = setup().await?;
    let (reach, _) = form();
    set_policy(&ds, Some((reach, Fast::F2)), false).await?;
    let t = ds.tenant("T-bal").id;
    let tree = p9_closure_rls::data::read_tree(&mut db::admin(DB).await?, t).await?;
    for (node, role) in [
        (t, p9_closure_rls::schema::ROOT_ROLE),
        (tree.ids[1], db::APP_ROLE),
        (*tree.ids.last().unwrap(), db::APP_ROLE),
    ] {
        db::begin(&mut conn, t, NodeBinding::Node(node), false).await?;
        let user: String = sqlx::query_scalar("SELECT current_user::text")
            .fetch_one(&mut *conn)
            .await?;
        db::rollback(&mut conn).await?;
        ensure!(user == role, "node {node}: {user}, not {role}");
    }
    set_policy(&ds, Some(form()), false).await?;
    Ok(())
}

/// R10: the fast path returns what the closure returns at root. Both are checked equal to the
/// oracle by `root_sees_the_tenant`; this compares the two directly, statement by statement.
#[tokio::test]
async fn fast_path_equals_closure() -> Result<()> {
    let (ds, mut conn) = setup().await?;
    let (reach, _) = form();
    for label in ["T-bal", "T-skew"] {
        let t = ds.tenant(label).id;
        let mut outs: Vec<Vec<Vec<String>>> = Vec::new();
        for fast in [Fast::F0, Fast::F1, Fast::F2] {
            set_policy(&ds, Some((reach, fast)), false).await?;
            db::begin(&mut conn, t, NodeBinding::Node(t), true).await?;
            let mut out = Vec::new();
            let pages = [
                queries::page("", t, queries::Order::Default, &None, &Pred::None, 50, 0),
                queries::page("", t, queries::Order::Default, &None, &Pred::None, 50, 950),
                queries::page("", t, queries::Order::AmountDesc, &None, &Pred::None, 50, 0),
            ];
            for mut qb in pages {
                let rows = qb.build().fetch_all(&mut *conn).await?;
                out.push(
                    rows.iter()
                        .map(|r| sqlx::Row::get::<String, _>(r, 0))
                        .collect(),
                );
            }
            let n: i64 = queries::count("", t, &None, &Pred::None)
                .build_query_scalar()
                .fetch_one(&mut *conn)
                .await?;
            out.push(vec![n.to_string()]);
            let g: Vec<String> = queries::aggregate("", t, &Pred::None)
                .build_query_scalar()
                .fetch_all(&mut *conn)
                .await?;
            out.push(g);
            let q = queries::tsquery_text(&[&ds.words[1], &ds.words[2]]);
            let s = queries::search("", t, &q, &queries::SearchScope::S2(Pred::None))
                .build()
                .fetch_all(&mut *conn)
                .await?;
            out.push(
                s.iter()
                    .map(|r| sqlx::Row::get::<Uuid, _>(r, 1).to_string())
                    .collect(),
            );
            db::commit(&mut conn).await?;
            outs.push(out);
        }
        ensure!(outs[0] == outs[1], "{label}: F0 and F1 differ at root");
    }
    set_policy(&ds, Some(form()), false).await?;
    Ok(())
}

#[tokio::test]
async fn out_of_reach_write_refused() -> Result<()> {
    let (ds, mut conn) = setup().await?;
    let t = ds.tenant("T-bal").id;
    let o = Oracle::read(t).await?;
    let mut rng = harness::rng(7);
    let pairs = o.sibling_pairs(40, &mut rng);
    let mut moved = 0;
    for (a, b) in pairs {
        let reach_a = o.reach(a);
        let reach_b = o.reach(b);
        let Some(mine) = o.recs.iter().find(|r| reach_a.contains(&r.node)) else {
            continue;
        };
        let Some(theirs) = o.recs.iter().find(|r| reach_b.contains(&r.node)) else {
            continue;
        };
        for cfg in [Cfg::P, Cfg::PA2] {
            // An insert at b's node.
            db::begin(&mut conn, t, NodeBinding::Node(a), false).await?;
            let rec = p9_closure_rls::data::random_record(&mut rng, &ds.words, b);
            let code = fails_with(queries::insert(t, &rec).build().fetch_all(&mut *conn)).await?;
            ensure!(code == "42501", "insert at a sibling's node: {code}");
            db::rollback(&mut conn).await?;
            // Moving my record to b's node.
            db::begin(&mut conn, t, NodeBinding::Node(a), false).await?;
            let p = harness::pred(&mut conn, cfg, t, a).await?;
            let code = fails_with(
                queries::update(t, mine.id, &Set::Node(b), "2026-01-01 00:00:00+00", &p)
                    .build()
                    .fetch_all(&mut *conn),
            )
            .await?;
            ensure!(code == "42501", "move to a sibling's node: {code}");
            db::rollback(&mut conn).await?;
            // An update and a delete of b's record affect nothing.
            db::begin(&mut conn, t, NodeBinding::Node(a), false).await?;
            let p = harness::pred(&mut conn, cfg, t, a).await?;
            let rows = queries::update(
                t,
                theirs.id,
                &Set::Amount("1.00".into()),
                "2026-01-01 00:00:00+00",
                &p,
            )
            .build()
            .fetch_all(&mut *conn)
            .await?;
            ensure!(rows.is_empty(), "update of a sibling's record");
            let del = sqlx::query(AssertSqlSafe(format!(
                "DELETE FROM {} AS t WHERE t.tenant_id = $1 AND t.id = $2",
                p9_closure_rls::schema::records_table(t)
            )))
            .bind(t)
            .bind(theirs.id)
            .execute(&mut *conn)
            .await?;
            ensure!(del.rows_affected() == 0, "delete of a sibling's record");
            db::rollback(&mut conn).await?;
        }
        moved += 1;
    }
    ensure!(moved >= 20, "only {moved} pairs with records on both sides");
    Ok(())
}

#[tokio::test]
async fn other_tenant_node_refused() -> Result<()> {
    let (ds, mut conn) = setup().await?;
    let t = ds.tenant("T-bal").id;
    let noise = ds.tenant("T-noise").id;
    let mut admin = db::admin(DB).await?;
    let noise_node: Uuid = sqlx::query_scalar(
        "SELECT id FROM org_node WHERE tenant_id = $1 AND parent_id IS NOT NULL LIMIT 1",
    )
    .bind(noise)
    .fetch_one(&mut admin)
    .await?;
    let mut rng = harness::rng(8);
    db::begin(&mut conn, t, NodeBinding::Node(t), false).await?;
    let rec = p9_closure_rls::data::random_record(&mut rng, &ds.words, noise_node);
    let code = fails_with(queries::insert(t, &rec).build().fetch_all(&mut *conn)).await?;
    ensure!(code == "42501", "insert at another tenant's node: {code}");
    db::rollback(&mut conn).await?;
    for node in [noise_node, noise] {
        db::begin(&mut conn, t, NodeBinding::Node(node), false).await?;
        let n: i64 = queries::count("", t, &None, &Pred::None)
            .build_query_scalar()
            .fetch_one(&mut *conn)
            .await?;
        ensure!(n == 0, "another tenant's node sees {n} records");
        db::rollback(&mut conn).await?;
    }
    Ok(())
}

#[tokio::test]
async fn no_node_no_rows() -> Result<()> {
    let (ds, mut conn) = setup().await?;
    let t = ds.tenant("T-bal").id;
    let o = Oracle::read(t).await?;
    let mut rng = harness::rng(9);
    for binding in [NodeBinding::Unset, NodeBinding::Empty] {
        db::begin(&mut conn, t, binding, false).await?;
        let n: i64 = queries::count("", t, &None, &Pred::None)
            .build_query_scalar()
            .fetch_one(&mut *conn)
            .await?;
        ensure!(n == 0, "{binding:?}: count {n}");
        let rows = queries::page("", t, queries::Order::Default, &None, &Pred::None, 50, 0)
            .build()
            .fetch_all(&mut *conn)
            .await?;
        ensure!(rows.is_empty(), "{binding:?}: page");
        let rows = queries::get("", t, o.recs[0].id, &Pred::None)
            .build()
            .fetch_all(&mut *conn)
            .await?;
        ensure!(rows.is_empty(), "{binding:?}: get");
        let q = queries::tsquery_text(&[&ds.words[1], &ds.words[2]]);
        let rows = queries::search("", t, &q, &queries::SearchScope::S2(Pred::None))
            .build()
            .fetch_all(&mut *conn)
            .await?;
        ensure!(rows.is_empty(), "{binding:?}: search S2");
        let rows = queries::search("", t, &q, &queries::SearchScope::S1(Pred::None))
            .build()
            .fetch_all(&mut *conn)
            .await?;
        ensure!(rows.is_empty(), "{binding:?}: search S1");
        db::rollback(&mut conn).await?;
        for node in [t, o.tree.ids[5]] {
            db::begin(&mut conn, t, binding, false).await?;
            let rec = p9_closure_rls::data::random_record(&mut rng, &ds.words, node);
            let code = fails_with(queries::insert(t, &rec).build().fetch_all(&mut *conn)).await?;
            ensure!(code == "42501", "{binding:?}: insert {code}");
            db::rollback(&mut conn).await?;
        }
    }
    Ok(())
}

#[tokio::test]
async fn with_check_has_no_fast_path() -> Result<()> {
    let (ds, mut conn) = setup().await?;
    let mut rng = harness::rng(10);
    for label in ["T-bal", "T-skew"] {
        let t = ds.tenant(label).id;
        db::begin(&mut conn, t, NodeBinding::Node(t), false).await?;
        let stranger = harness::random_uuid(&mut rng);
        let rec = p9_closure_rls::data::random_record(&mut rng, &ds.words, stranger);
        let code = fails_with(queries::insert(t, &rec).build().fetch_all(&mut *conn)).await?;
        ensure!(
            code == "42501",
            "{label}: insert at a node outside the tree, at root: {code}"
        );
        db::rollback(&mut conn).await?;
    }
    Ok(())
}

#[tokio::test]
async fn app_predicate_isolates_alone() -> Result<()> {
    let (ds, mut conn) = setup().await?;
    for (i, label) in ["T-bal", "T-skew"].iter().enumerate() {
        let n = harness::sibling_never_visible(
            &mut conn,
            &ds,
            label,
            &[Cfg::OnlyA1, Cfg::OnlyA2],
            200 + i as u64,
        )
        .await?;
        eprintln!("R14 {label}: {n} checks");
        // Negative control: with no predicate and RLS off, a sibling's rows come back.
        let t = ds.tenant(label).id;
        let o = Oracle::read(t).await?;
        let a = o.tree.ids[o.tree.children[0][0]];
        let r = check_reads(&mut conn, &o, &ds.words, Cfg::OnlyNone, a).await;
        ensure!(
            r.is_err(),
            "{label}: RLS off and no predicate still isolated: the control is broken"
        );
    }
    Ok(())
}

/// R15: the policy alone (the app predicate widened to the whole tenant, i.e. left out) still
/// gives the oracle's rows. R1 runs `Cfg::P` too; this is the explicit case.
#[tokio::test]
async fn policy_isolates_alone() -> Result<()> {
    let (ds, mut conn) = setup().await?;
    for (i, label) in ["T-bal", "T-skew"].iter().enumerate() {
        let n = harness::sibling_never_visible(&mut conn, &ds, label, &[Cfg::P], 300 + i as u64)
            .await?;
        eprintln!("R15 {label}: {n} checks");
    }
    Ok(())
}

#[tokio::test]
async fn permissive_policy_leaks() -> Result<()> {
    let (ds, mut conn) = setup().await?;
    set_policy(&ds, Some(form()), true).await?;
    let t = ds.tenant("T-bal").id;
    let o = Oracle::read(t).await?;
    let a = o.tree.ids[o.tree.children[0][0]];
    let r = check_reads(&mut conn, &o, &ds.words, Cfg::P, a).await;
    set_policy(&ds, Some(form()), false).await?;
    let e = r.err().ok_or_else(|| {
        anyhow::anyhow!("a permissive org_node_reach isolated: C1 would not be needed")
    })?;
    eprintln!("R16 leak, as expected: {e:#}");
    // And the restrictive one isolates the same node.
    check_reads(&mut conn, &o, &ds.words, Cfg::P, a).await?;
    Ok(())
}
