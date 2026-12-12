//! The timing runs (spec §2.3, §2.4) on `p9_bench`, one client through PgBouncer.
//!
//! - `bench round1`: every `<reach>` × `<fast path>` form under P (no app predicate) on T-bal,
//!   Q1, Q4, Q5 at root, mid and leaf, and the baseline; writes `results/round1.{json,md}`.
//! - `bench round2 <E1|E2|E3> <F0|F1> <K>`: the whole matrix under B, P, P+A1, P+A2; writes
//!   `results/round2.{json,md}` and one plan per cell under `results/plans/round2/`; with
//!   `P9_TAG=t`, `round2-t` instead (a partial re-run: `P9_QUERIES`, `P9_CFGS`).
//! - `bench ksweep <E?> <F?> <K>…`: P+A2 at the mid points for several `K`.
//! - `bench q9 <E?> <F?> <K>`: node moves, with Q1, Q7 and Q8 running at other nodes.
//! - `bench binding`: `begin_tenant` with and without the node setting.
//!
//! `P9_SAMPLES` (default 500) and `P9_CELL_SECS` (default 20) bound each (configuration, query,
//! reach point): a point stops after its samples or once it has spent the cap with at least 50.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use anyhow::{Result, bail};
use p9_closure_rls::data::{Dataset, Point, TenantData, random_record};
use p9_closure_rls::db::{self, NodeBinding};
use p9_closure_rls::harness::{self, Cfg as HCfg, set_policy};
use p9_closure_rls::moves::{Moved, move_subtree};
use p9_closure_rls::queries::{self, EXPLAIN, Filter, Order, Pred, SearchScope, Set};
use p9_closure_rls::schema::{Fast, Reach};
use p9_closure_rls::stats::{Summary, summarize};
use rand::seq::{IndexedRandom, SliceRandom};
use rand::{Rng, SeedableRng};
use rand_chacha::ChaCha8Rng;
use serde::Serialize;
use sqlx::{AssertSqlSafe, Executor, PgConnection, Row};
use uuid::Uuid;

const DB: &str = "p9_bench";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
enum Q {
    Q1p1,
    Q1p20,
    Q1cur,
    Q2,
    Q3,
    Q4,
    Q4f,
    Q5,
    Q6s1,
    Q6s2,
    Q7in,
    Q7out,
    Q8ins,
    Q8amt,
    Q8node,
}

impl Q {
    const ALL: [Q; 15] = [
        Q::Q1p1,
        Q::Q1p20,
        Q::Q1cur,
        Q::Q2,
        Q::Q3,
        Q::Q4,
        Q::Q4f,
        Q::Q5,
        Q::Q6s1,
        Q::Q6s2,
        Q::Q7in,
        Q::Q7out,
        Q::Q8ins,
        Q::Q8amt,
        Q::Q8node,
    ];

    fn name(self) -> &'static str {
        match self {
            Q::Q1p1 => "Q1 page 1",
            Q::Q1p20 => "Q1 page 20",
            Q::Q1cur => "Q1 cursor",
            Q::Q2 => "Q2 -amount",
            Q::Q3 => "Q3 filter",
            Q::Q4 => "Q4 count",
            Q::Q4f => "Q4 count filtered",
            Q::Q5 => "Q5 aggregate",
            Q::Q6s1 => "Q6 search S1",
            Q::Q6s2 => "Q6 search S2",
            Q::Q7in => "Q7 get in reach",
            Q::Q7out => "Q7 get out of reach",
            Q::Q8ins => "Q8 insert",
            Q::Q8amt => "Q8 update amount",
            Q::Q8node => "Q8 update node",
        }
    }

    /// The §2.4 target at a non-root point, against the baseline `b`.
    fn target(self, root: bool, b: Summary, s: Summary) -> (bool, String) {
        let (p50, p99) = (b.p50_ms, b.p99_ms);
        match self {
            Q::Q7in | Q::Q7out => (
                s.p99_ms <= 1.2 * p99 + 0.2,
                format!("p99 ≤ {:.2}", 1.2 * p99 + 0.2),
            ),
            Q::Q8ins | Q::Q8amt | Q::Q8node => {
                (s.p99_ms <= p99 + 0.5, format!("p99 ≤ {:.2}", p99 + 0.5))
            }
            _ if root => (
                s.p50_ms <= 1.1 * p50 + 0.2 && s.p99_ms <= 1.2 * p99 + 0.5,
                format!("p50 ≤ {:.2}, p99 ≤ {:.2}", 1.1 * p50 + 0.2, 1.2 * p99 + 0.5),
            ),
            Q::Q4 | Q::Q4f | Q::Q5 => (s.p99_ms <= 1.25 * p99, format!("p99 ≤ {:.2}", 1.25 * p99)),
            _ => {
                let bound = (1.5 * p99).max(p99 + 5.0);
                (s.p99_ms <= bound, format!("p99 ≤ {bound:.2}"))
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
enum Cfg {
    B,
    P,
    PA1,
    PA2(i64),
}

impl Cfg {
    fn name(self) -> String {
        match self {
            Cfg::B => "B".into(),
            Cfg::P => "P".into(),
            Cfg::PA1 => "P+A1".into(),
            Cfg::PA2(k) => format!("P+A2(K={k})"),
        }
    }
}

struct Run {
    reach: Reach,
    words: Vec<String>,
    samples: usize,
    cap: Duration,
    min: usize,
    /// `P9_BYID=none`.
    byid_none: bool,
    /// `P9_UNPREPARED=1`.
    unprepared: bool,
}

impl Run {
    async fn pred(&self, conn: &mut PgConnection, cfg: Cfg, t: Uuid, node: Uuid) -> Result<Pred> {
        Ok(match cfg {
            Cfg::B | Cfg::P => Pred::None,
            Cfg::PA1 => Pred::Sub {
                reach: self.reach,
                tenant: t,
                node,
            },
            Cfg::PA2(k) => harness::a2(conn, self.reach, t, node, k).await?,
        })
    }

    fn scope(&self, s2: bool, cfg: Cfg, root: bool, pred: &Pred) -> SearchScope {
        if cfg == Cfg::B {
            return if s2 {
                SearchScope::S2(Pred::None)
            } else {
                SearchScope::Tenant
            };
        }
        harness::search_scope(s2, HCfg::P, root, pred)
    }

    /// One request: the timed part is the app predicate's lookup and the request's statements.
    /// `None`: not applicable at this point.
    async fn exec(
        &self,
        conn: &mut PgConnection,
        cfg: Cfg,
        q: Q,
        tenant: &TenantData,
        p: &Point,
        rng: &mut ChaCha8Rng,
        explain: bool,
    ) -> Result<Option<(Duration, Option<String>)>> {
        let t = tenant.id;
        let root = p.node == t;
        let needs_record = matches!(q, Q::Q7in | Q::Q8amt | Q::Q8node);
        if (needs_record && p.in_ids.is_empty()) || (q == Q::Q7out && p.out_ids.is_empty()) {
            return Ok(None);
        }
        let cursor = if cfg == Cfg::B {
            &tenant.cursor_after
        } else {
            &p.cursor_after
        };
        if q == Q::Q1cur && cursor.is_none() {
            return Ok(None);
        }
        let in_id = p.in_ids.choose(rng).copied();
        let out_id = p.out_ids.choose(rng).copied().unwrap_or_default();
        let other_node = *p.nodes_in_reach.choose(rng).unwrap();
        let rec = random_record(rng, &self.words, p.node);
        let filter = Some(Filter {
            status: p9_closure_rls::data::STATUSES[rng.random_range(0..8)].into(),
            contains: self.words.choose(rng).unwrap().clone(),
        });
        let words: Vec<&String> = self.words.choose_multiple(rng, 2).collect();
        let tsq = queries::tsquery_text(&[words[0], words[1]]);
        let pre = if explain { EXPLAIN } else { "" };
        db::begin(conn, t, NodeBinding::Node(p.node), false).await?;
        let start = Instant::now();
        // Round 3 (RESULT.md): P9_BYID=none sends a by-id statement (Q7, Q8) with no app
        // predicate, so the policy alone isolates it (R15) and there is no reach lookup.
        let by_id = matches!(q, Q::Q7in | Q::Q7out | Q::Q8ins | Q::Q8amt | Q::Q8node);
        let pred = if by_id && self.byid_none {
            Pred::None
        } else {
            self.pred(conn, cfg, t, p.node).await?
        };
        // P9_UNPREPARED=1 sends the collection statements (Q1–Q6) unnamed, so Postgres plans
        // each with its values and never settles on a generic plan.
        let persistent = !self.unprepared;
        let mut plan = None;
        macro_rules! run {
            ($qb:expr) => {{
                let mut qb = $qb;
                if explain {
                    plan = Some(queries::explain(conn, qb).await?);
                } else if by_id {
                    qb.build().fetch_all(&mut *conn).await?;
                } else {
                    qb.build()
                        .persistent(persistent)
                        .fetch_all(&mut *conn)
                        .await?;
                }
            }};
        }
        match q {
            Q::Q1p1 => run!(queries::page(pre, t, Order::Default, &None, &pred, 50, 0)),
            Q::Q1p20 => run!(queries::page(pre, t, Order::Default, &None, &pred, 50, 950)),
            Q::Q1cur => run!(queries::cursor_page(
                pre,
                t,
                cursor.as_ref().unwrap(),
                &pred,
                51
            )),
            Q::Q2 => run!(queries::page(
                pre,
                t,
                Order::AmountDesc,
                &None,
                &pred,
                50,
                0
            )),
            Q::Q3 => run!(queries::page(pre, t, Order::Default, &filter, &pred, 50, 0)),
            Q::Q4 => run!(queries::count(pre, t, &None, &pred)),
            Q::Q4f => run!(queries::count(pre, t, &filter, &pred)),
            Q::Q5 => run!(queries::aggregate(pre, t, &pred)),
            Q::Q6s1 | Q::Q6s2 => {
                let scope = self.scope(q == Q::Q6s2, cfg, root, &pred);
                if explain {
                    plan =
                        Some(queries::explain(conn, queries::search(pre, t, &tsq, &scope)).await?);
                } else {
                    let rows = queries::search("", t, &tsq, &scope)
                        .build()
                        .persistent(persistent)
                        .fetch_all(&mut *conn)
                        .await?;
                    let ids: Vec<Uuid> = rows
                        .iter()
                        .take(queries::SEARCH_PAGE as usize)
                        .map(|r| r.get(1))
                        .collect();
                    if !ids.is_empty() {
                        queries::labels("", t, &ids, &pred)
                            .build()
                            .persistent(persistent)
                            .fetch_all(&mut *conn)
                            .await?;
                    }
                }
            }
            Q::Q7in => run!(queries::get(pre, t, in_id.unwrap(), &pred)),
            Q::Q7out => run!(queries::get(pre, t, out_id, &pred)),
            Q::Q8ins => {
                queries::insert(t, &rec)
                    .build()
                    .fetch_all(&mut *conn)
                    .await?;
            }
            Q::Q8amt | Q::Q8node => {
                let id = in_id.unwrap();
                queries::lock_row(t, id, &pred)
                    .build()
                    .fetch_all(&mut *conn)
                    .await?;
                let set = if q == Q::Q8amt {
                    Set::Amount(rec.amount.clone())
                } else {
                    Set::Node(other_node)
                };
                queries::update(t, id, &set, &rec.created_at, &pred)
                    .build()
                    .fetch_all(&mut *conn)
                    .await?;
            }
        }
        let took = start.elapsed();
        db::rollback(conn).await?;
        Ok(Some((took, plan)))
    }

    /// One (configuration, query) over `points`: 20 warm-ups mixing the points, then the samples
    /// per point, interleaved in random order.
    async fn cell(
        &self,
        conn: &mut PgConnection,
        cfg: Cfg,
        q: Q,
        tenant: &TenantData,
        points: &[&Point],
        rng: &mut ChaCha8Rng,
    ) -> Result<Vec<Option<Summary>>> {
        // 20 warm-ups (prepared statements reach their generic plans after 5), at most
        // `P9_WARMUP_SECS` (default 10) once 6 have run.
        let warm = Instant::now();
        let warm_cap = Duration::from_secs(env_num("P9_WARMUP_SECS", 10));
        for i in 0..20 {
            if i >= 6 && warm.elapsed() >= warm_cap {
                break;
            }
            let p = points.choose(rng).unwrap();
            self.exec(conn, cfg, q, tenant, p, rng, false).await?;
        }
        let mut order: Vec<usize> = (0..points.len())
            .flat_map(|i| std::iter::repeat_n(i, self.samples))
            .collect();
        order.shuffle(rng);
        let mut samples: Vec<Vec<Duration>> = vec![vec![]; points.len()];
        let mut spent = vec![Duration::ZERO; points.len()];
        let mut na = vec![false; points.len()];
        for i in order {
            if na[i] || (spent[i] >= self.cap && samples[i].len() >= self.min) {
                continue;
            }
            let t0 = Instant::now();
            match self
                .exec(conn, cfg, q, tenant, points[i], rng, false)
                .await?
            {
                Some((d, _)) => samples[i].push(d),
                None => na[i] = true,
            }
            spent[i] += t0.elapsed();
        }
        Ok(samples
            .iter_mut()
            .zip(na)
            .map(|(s, na)| if na { None } else { Some(summarize(s)) })
            .collect())
    }
}

#[derive(Clone, Debug, Serialize)]
struct Row_ {
    tree: String,
    point: String,
    cfg: String,
    query: String,
    summary: Option<Summary>,
    baseline: Option<Summary>,
    target: Option<String>,
    pass: Option<bool>,
}

fn out(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("results")
        .join(name)
}

fn parse_form(a: &[String]) -> Result<(Reach, Fast, i64)> {
    let reach = match a.get(2).map(String::as_str) {
        Some("E1") => Reach::E1,
        Some("E2") => Reach::E2,
        Some("E3") => Reach::E3,
        Some("E4") => Reach::E4,
        _ => bail!("reach form E1|E2|E3"),
    };
    let fast = match a.get(3).map(String::as_str) {
        Some("F0") => Fast::F0,
        Some("F1") => Fast::F1,
        Some("F2") => Fast::F2,
        _ => bail!("fast path F0|F1|F2"),
    };
    let k = a.get(4).map(|s| s.parse()).transpose()?.unwrap_or(2048);
    Ok((reach, fast, k))
}

/// Round 2's configurations: `P9_CFGS` (comma-separated of B, P, PA1, PA2; default all four).
fn cfgs(k: i64) -> Vec<Cfg> {
    let names = std::env::var("P9_CFGS").unwrap_or_else(|_| "B,P,PA1,PA2".into());
    names
        .split(',')
        .filter_map(|n| match n.trim() {
            "B" => Some(Cfg::B),
            "P" => Some(Cfg::P),
            "PA1" => Some(Cfg::PA1),
            "PA2" => Some(Cfg::PA2(k)),
            _ => None,
        })
        .collect()
}

fn env_num(name: &str, default: u64) -> u64 {
    std::env::var(name)
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(default)
}

async fn connect() -> Result<sqlx::pool::PoolConnection<sqlx::Postgres>> {
    let pool = db::app_pool(DB, true, 1).await?;
    Ok(pool.acquire().await?)
}

fn fmt(s: &Option<Summary>) -> String {
    match s {
        Some(s) => format!("{:.2} / {:.2}", s.p50_ms, s.p99_ms),
        None => "n/a".into(),
    }
}

fn markdown(title: &str, rows: &[Row_]) -> String {
    let mut md = format!(
        "# {title}\n\np50 / p99 in ms, client round trip through PgBouncer. `B`: the baseline at the tenant's root (no policy, no predicate).\n\n"
    );
    md.push_str("| Tree | Point | Query | Config | p50 / p99 | B p50 / p99 | Target | Pass |\n|---|---|---|---|---|---|---|---|\n");
    for r in rows {
        md.push_str(&format!(
            "| {} | {} | {} | {} | {} | {} | {} | {} |\n",
            r.tree,
            r.point,
            r.query,
            r.cfg,
            fmt(&r.summary),
            fmt(&r.baseline),
            r.target.clone().unwrap_or_default(),
            match r.pass {
                Some(true) => "✅",
                Some(false) => "❌",
                None => "",
            }
        ));
    }
    md
}

/// Runs `cfgs` × `queries` over the points of `trees`; `B` at root only.
async fn vacuum(ds: &Dataset) -> Result<()> {
    let mut admin = db::admin(&ds.db).await?;
    for t in harness::tree_scoped(ds) {
        admin
            .execute(sqlx::raw_sql(AssertSqlSafe(format!("VACUUM {t}"))))
            .await?;
    }
    Ok(())
}

async fn matrix(
    run: &Run,
    ds: &Dataset,
    trees: &[&str],
    cfgs: &[Cfg],
    qs: &[Q],
    form: Option<(Reach, Fast)>,
    plans: Option<&str>,
) -> Result<Vec<Row_>> {
    let mut conn = connect().await?;
    let mut rng = ChaCha8Rng::seed_from_u64(42);
    let mut baseline: BTreeMap<(String, String), Summary> = BTreeMap::new();
    let mut rows = Vec::new();
    for &cfg in cfgs {
        set_policy(ds, if cfg == Cfg::B { None } else { form }, false).await?;
        // Every configuration starts from the same visibility map: the rolled-back writes of Q8
        // leave dead tuples, which turn index-only scans into heap fetches for the next one.
        vacuum(ds).await?;
        for &label in trees {
            let tenant = ds.tenant(label);
            let points: Vec<&Point> = if cfg == Cfg::B {
                vec![&tenant.points[0]]
            } else {
                tenant.points.iter().collect()
            };
            let only: Option<Vec<String>> = std::env::var("P9_QUERIES")
                .ok()
                .map(|v| v.split(',').map(str::to_owned).collect());
            for &q in qs {
                if let Some(only) = &only {
                    if !only.iter().any(|o| format!("{q:?}") == *o) {
                        continue;
                    }
                }
                let t0 = Instant::now();
                let sums = run
                    .cell(&mut conn, cfg, q, tenant, &points, &mut rng)
                    .await?;
                for (p, s) in points.iter().zip(sums) {
                    if cfg == Cfg::B {
                        if let Some(s) = s {
                            baseline.insert((label.into(), q.name().into()), s);
                        }
                    }
                    let b = baseline
                        .get(&(label.to_string(), q.name().to_string()))
                        .copied();
                    let (pass, target) = match (cfg, b, s) {
                        (Cfg::B, _, _) | (_, None, _) | (_, _, None) => (None, None),
                        (_, Some(b), Some(s)) => {
                            let (ok, t) = q.target(p.node == tenant.id, b, s);
                            (Some(ok), Some(t))
                        }
                    };
                    rows.push(Row_ {
                        tree: label.into(),
                        point: p.label.clone(),
                        cfg: cfg.name(),
                        query: q.name().into(),
                        summary: s,
                        baseline: b,
                        target,
                        pass,
                    });
                    if let Some(dir) = plans {
                        if let Some((_, Some(plan))) = run
                            .exec(&mut conn, cfg, q, tenant, p, &mut rng, true)
                            .await?
                        {
                            let d = out(&format!("plans/{dir}"));
                            std::fs::create_dir_all(&d)?;
                            let f = format!("{label}-{}-{}-{}.txt", p.label, cfg.name(), q.name())
                                .replace([' ', '(', ')', '='], "_")
                                .replace('+', "");
                            std::fs::write(d.join(f), plan)?;
                        }
                    }
                    let r = rows.last().unwrap();
                    eprintln!(
                        "{:7} {:10} {:12} {:22} {:>16}  {}",
                        label,
                        p.label,
                        cfg.name(),
                        q.name(),
                        fmt(&r.summary),
                        match r.pass {
                            Some(true) => "pass",
                            Some(false) => "FAIL",
                            None => "",
                        }
                    );
                }
                let _ = t0;
            }
        }
    }
    Ok(rows)
}

/// The binding's cost (§2.3): `begin_tenant`'s one message today (tenant only), with a non-root
/// node, and with the root node, which under F2 (C10) also takes the root role. Interleaved.
async fn binding(ds: &Dataset, form: (Reach, Fast)) -> Result<()> {
    set_policy(ds, Some(form), false).await?;
    let tenant = ds.tenant("T-bal");
    let t = tenant.id;
    let node = tenant.points.iter().find(|p| p.node != t).unwrap().node;
    let mut conn = connect().await?;
    let mut times: [Vec<Duration>; 3] = Default::default();
    for i in 0..30_000 {
        let k = i % 3;
        let t0 = Instant::now();
        match k {
            0 => db::begin_without_node(&mut conn, t).await?,
            1 => db::begin(&mut conn, t, NodeBinding::Node(node), false).await?,
            _ => db::begin(&mut conn, t, NodeBinding::Node(t), false).await?,
        }
        times[k].push(t0.elapsed());
        db::rollback(&mut conn).await?;
    }
    let [a, b, c] = times.map(|mut v| summarize(&mut v));
    let md = format!(
        "# The binding's cost\n\n`begin_tenant`'s one message (`BEGIN` and the `set_config` calls), \
         10,000 each, interleaved, through PgBouncer, with {:?} {:?} in place (p50 / p99 ms; the \
         rollback is not timed).\n\n| Binding | p50 / p99 |\n|---|---|\n\
         | tenant only (today) | {:.3} / {:.3} |\n\
         | tenant and a non-root node | {:.3} / {:.3} |\n\
         | tenant and the root node{} | {:.3} / {:.3} |\n",
        form.0,
        form.1,
        a.p50_ms,
        a.p99_ms,
        b.p50_ms,
        b.p99_ms,
        if form.1 == Fast::F2 {
            ", taking the root role (C10)"
        } else {
            ""
        },
        c.p50_ms,
        c.p99_ms
    );
    eprintln!("{md}");
    std::fs::write(out("binding.md"), md)?;
    Ok(())
}

/// `"p50 ≤ 1.2, p99 ≤ 3.4"` → the bound named `which`.
fn bound(target: &str, which: &str) -> Option<f64> {
    let rest = &target[target.find(&format!("{which} ≤ "))? + which.len() + " ≤ ".len()..];
    rest.split(|c: char| c == ',' || c.is_whitespace())
        .next()?
        .parse()
        .ok()
}

async fn q9(run: &Run, ds: &Dataset, form: (Reach, Fast), k: i64) -> Result<()> {
    set_policy(ds, Some(form), false).await?;
    // Round 3's targets for the same (tree, point, query) under P+A2: Q9's readers must stay
    // within them while the moves run.
    let mut targets: std::collections::HashMap<(String, String, String), String> =
        Default::default();
    if let Ok(bytes) = std::fs::read(out("round2-r3.json")) {
        let rows: Vec<serde_json::Value> = serde_json::from_slice(&bytes)?;
        for r in rows {
            if let (Some(tree), Some(point), Some(query), Some(target)) = (
                r["tree"].as_str(),
                r["point"].as_str(),
                r["query"].as_str(),
                r["target"].as_str(),
            ) {
                if r["cfg"].as_str() != Some("B") {
                    targets.insert((tree.into(), point.into(), query.into()), target.into());
                }
            }
        }
    }
    let mut md = String::from(
        "# Q9: node moves\n\nEach move is one transaction (begin, the tree lock, the closure rewrite, commit), timed from the client. While the moves run, a second client runs Q1 page 1, Q7 and Q8 at other reach points under P+A2.\n\n",
    );
    let mut admin = db::admin(DB).await?;
    for label in ["T-bal", "T-skew"] {
        let tenant = ds.tenant(label);
        let t = tenant.id;
        let tree = p9_closure_rls::data::read_tree(&mut admin, t).await?;
        let d1: Vec<usize> = tree.children[0].clone();
        // The subtree to move and its two parents.
        let (s, p1, p2) = if label == "T-bal" {
            // The last depth-2 node of the last depth-1 node, between the last two depth-1 nodes:
            // the mid point (the first depth-2 node) is untouched.
            let p1 = *d1.last().unwrap();
            let s = *tree.children[p1].last().unwrap();
            (s, p1, d1[d1.len() - 2])
        } else {
            let heavy = *d1.iter().max_by_key(|&&c| tree.subtree(c).len()).unwrap();
            let s = *tree.children[heavy]
                .iter()
                .max_by_key(|&&c| tree.subtree(c).len())
                .unwrap();
            let other = *d1
                .iter()
                .filter(|&&c| c != heavy)
                .max_by_key(|&&c| tree.subtree(c).len())
                .unwrap();
            (s, heavy, other)
        };
        let size = tree.subtree(s).len();
        let s_depth = tree.depth[s];
        let (sid, p1id, p2id) = (tree.ids[s], tree.ids[p1], tree.ids[p2]);
        // Readers at points outside the moved subtree.
        let moved: std::collections::HashSet<Uuid> =
            tree.subtree(s).into_iter().map(|i| tree.ids[i]).collect();
        let readers: Vec<Point> = tenant
            .points
            .iter()
            .filter(|p| !moved.contains(&p.node))
            .cloned()
            .collect();
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let reader_run = Run {
            reach: run.reach,
            words: run.words.clone(),
            samples: run.samples,
            cap: run.cap,
            min: run.min,
            byid_none: run.byid_none,
            unprepared: run.unprepared,
        };
        let stop2 = stop.clone();
        let tenant2 = tenant.clone();
        let reader = tokio::spawn(async move {
            let mut conn = connect().await?;
            let mut rng = ChaCha8Rng::seed_from_u64(7);
            let mut samples: BTreeMap<(String, &'static str), Vec<Duration>> = BTreeMap::new();
            while !stop2.load(std::sync::atomic::Ordering::Relaxed) {
                let p = readers.choose(&mut rng).unwrap();
                let q = *[Q::Q1p1, Q::Q7in, Q::Q8amt].choose(&mut rng).unwrap();
                if let Some((d, _)) = reader_run
                    .exec(&mut conn, Cfg::PA2(k), q, &tenant2, p, &mut rng, false)
                    .await?
                {
                    samples
                        .entry((p.label.clone(), q.name()))
                        .or_default()
                        .push(d);
                }
            }
            anyhow::Ok(samples)
        });
        let mut conn = connect().await?;
        let mut times = Vec::new();
        for i in 0..50 {
            let to = if i % 2 == 0 { p2id } else { p1id };
            let t0 = Instant::now();
            db::begin(&mut conn, t, NodeBinding::Node(t), false).await?;
            if move_subtree(&mut conn, t, sid, to).await? != Moved::Done {
                bail!("a cycle");
            }
            db::commit(&mut conn).await?;
            times.push(t0.elapsed());
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        let samples = reader.await??;
        let m = summarize(&mut times);
        md.push_str(&format!(
            "## {label}\n\nSubtree of {size} nodes at depth {} moved 50 times between two depth-1 parents: p50 {:.1} ms, p99 {:.1} ms, max {:.1} ms (target p99 ≤ 250 ms: {}).\n\n| Point | Query | n | p50 / p99 during moves | Round 3's target | Pass |\n|---|---|---|---|---|---|\n",
            s_depth,
            m.p50_ms,
            m.p99_ms,
            m.max_ms,
            if m.p99_ms <= 250.0 { "✅" } else { "❌" }
        ));
        for ((p, q), mut v) in samples {
            let x = summarize(&mut v);
            let target = targets
                .get(&(label.to_owned(), p.clone(), q.to_owned()))
                .cloned()
                .unwrap_or_default();
            let pass = match (bound(&target, "p50"), bound(&target, "p99")) {
                (None, None) => "",
                (p50, p99) => {
                    if p50.is_none_or(|b| x.p50_ms <= b) && p99.is_none_or(|b| x.p99_ms <= b) {
                        "✅"
                    } else {
                        "❌"
                    }
                }
            };
            md.push_str(&format!(
                "| {p} | {q} | {} | {:.2} / {:.2} | {target} | {pass} |\n",
                x.n, x.p50_ms, x.p99_ms
            ));
        }
        md.push('\n');
    }
    eprintln!("{md}");
    std::fs::write(out("q9.md"), md)?;
    Ok(())
}

#[tokio::main]
async fn main() -> Result<()> {
    let a: Vec<String> = std::env::args().collect();
    let ds = Dataset::read(DB)?;
    let mut run = Run {
        reach: Reach::E2,
        words: ds.words.clone(),
        samples: env_num("P9_SAMPLES", 500) as usize,
        cap: Duration::from_secs(env_num("P9_CELL_SECS", 20)),
        min: env_num("P9_MIN_SAMPLES", 50) as usize,
        byid_none: std::env::var("P9_BYID").as_deref() == Ok("none"),
        unprepared: std::env::var("P9_UNPREPARED").as_deref() == Ok("1"),
    };
    match a.get(1).map(String::as_str) {
        Some("round1") => {
            let qs = [Q::Q1p1, Q::Q1p20, Q::Q1cur, Q::Q4, Q::Q4f, Q::Q5];
            let mut rows = Vec::new();
            let only: Vec<String> = a[2..].to_vec();
            for reach in Reach::ALL {
                for fast in [Fast::F0, Fast::F1] {
                    if !only.is_empty() && !only.contains(&format!("{reach:?}{fast:?}")) {
                        continue;
                    }
                    run.reach = reach;
                    let mut r = matrix(
                        &run,
                        &ds,
                        &["T-bal"],
                        &[Cfg::B, Cfg::P],
                        &qs,
                        Some((reach, fast)),
                        None,
                    )
                    .await?;
                    if !rows.is_empty() {
                        r.retain(|x| x.cfg != "B");
                    }
                    for x in &mut r {
                        x.cfg = format!("P {reach:?} {fast:?}");
                    }
                    rows.extend(r);
                }
            }
            std::fs::write(out("round1.json"), serde_json::to_vec_pretty(&rows)?)?;
            std::fs::write(
                out("round1.md"),
                markdown("Round 1: the policy forms under P on T-bal", &rows),
            )?;
        }
        Some("round2") => {
            let (reach, fast, k) = parse_form(&a)?;
            run.reach = reach;
            // P9_TAG names a partial re-run (with P9_QUERIES/P9_CFGS) so it keeps the full run.
            let name = match std::env::var("P9_TAG") {
                Ok(t) if !t.is_empty() => format!("round2-{t}"),
                _ => "round2".to_owned(),
            };
            let rows = matrix(
                &run,
                &ds,
                &["T-bal", "T-skew"],
                &cfgs(k),
                &Q::ALL,
                Some((reach, fast)),
                Some(&name),
            )
            .await?;
            std::fs::write(
                out(&format!("{name}.json")),
                serde_json::to_vec_pretty(&rows)?,
            )?;
            std::fs::write(
                out(&format!("{name}.md")),
                markdown(&format!("Round 2: {reach:?} {fast:?}, K = {k}"), &rows),
            )?;
        }
        Some("ksweep") => {
            let (reach, fast, _) = parse_form(&a)?;
            run.reach = reach;
            let ks: Vec<i64> = a[4..].iter().map(|s| s.parse()).collect::<Result<_, _>>()?;
            let mut cfgs = vec![Cfg::B];
            cfgs.extend(ks.iter().map(|&k| Cfg::PA2(k)));
            let qs = [Q::Q1p1, Q::Q1p20, Q::Q3, Q::Q4, Q::Q5];
            let rows = matrix(
                &run,
                &ds,
                &["T-bal", "T-skew"],
                &cfgs,
                &qs,
                Some((reach, fast)),
                None,
            )
            .await?;
            std::fs::write(out("ksweep.json"), serde_json::to_vec_pretty(&rows)?)?;
            std::fs::write(
                out("ksweep.md"),
                markdown(&format!("K sweep: {reach:?} {fast:?}"), &rows),
            )?;
        }
        Some("q9") => {
            let (reach, fast, k) = parse_form(&a)?;
            run.reach = reach;
            q9(&run, &ds, (reach, fast), k).await?;
        }
        Some("binding") => {
            let (reach, fast, _) = parse_form(&a)?;
            binding(&ds, (reach, fast)).await?
        }
        Some("settings") => {
            let mut conn = connect().await?;
            let rows: Vec<(String, String)> = sqlx::query_as(
                "SELECT name, setting FROM pg_settings WHERE name IN ('server_version', 'shared_buffers', 'work_mem', \
                 'effective_cache_size', 'random_page_cost', 'max_parallel_workers_per_gather', 'plan_cache_mode', 'jit', \
                 'fsync', 'synchronous_commit') ORDER BY name",
            )
            .fetch_all(&mut *conn)
            .await?;
            let text: String = rows.iter().map(|(n, v)| format!("{n} = {v}\n")).collect();
            std::fs::write(out("postgres-settings.txt"), text)?;
        }
        _ => bail!("bench round1 | round2 E? F? K | ksweep E? F? K… | q9 E? F? K | binding E? F?"),
    }
    Ok(())
}
