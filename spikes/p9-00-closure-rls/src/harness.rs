//! The correctness harness (spec §2.5): the oracle, the configurations and the checks of Q1–Q7 at
//! a node against the oracle's rows. The tests in `tests/` run on `p9_correct`.

use std::collections::{BTreeMap, HashMap, HashSet};

use anyhow::{Result, bail, ensure};
use rand::seq::IndexedRandom;
use rand::{Rng, SeedableRng};
use rand_chacha::ChaCha8Rng;
use sqlx::{AssertSqlSafe, Executor, PgConnection, Row};
use uuid::Uuid;

use crate::data::{Dataset, read_tree, timestamp};
use crate::db::{self, NodeBinding};
use crate::queries::{self, Filter, Order, Pred, SearchScope};
use crate::schema::{self, Fast, Reach, records_table};
use crate::tree::Tree;

pub const DB: &str = "p9_correct";

/// The policy form under test: `P9_REACH` (E1–E4; default E2) and `P9_FAST` (F0, F1;
/// default F1; RESULT.md's choice is E2 F1). Round 1 of the bench picks them; `run.sh` passes them on.
pub fn form() -> (Reach, Fast) {
    let reach = match std::env::var("P9_REACH").as_deref() {
        Ok("E1") => Reach::E1,
        Ok("E3") => Reach::E3,
        Ok("E4") => Reach::E4,
        _ => Reach::E2,
    };
    let fast = match std::env::var("P9_FAST").as_deref() {
        Ok("F0") => Fast::F0,
        Ok("F2") => Fast::F2,
        _ => Fast::F1,
    };
    (reach, fast)
}

/// A2's `K` (`P9_K`, default 2048).
pub fn k() -> i64 {
    std::env::var("P9_K")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(2048)
}

pub fn pairs() -> usize {
    std::env::var("P9_PAIRS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(200)
}

/// The tree-scoped tables of `ds`.
pub fn tree_scoped(ds: &Dataset) -> Vec<String> {
    let mut v: Vec<String> = ds.tenants.iter().map(|t| records_table(t.id)).collect();
    v.push(schema::SEARCH_NODE.into());
    v
}

/// F2's root role, made once per database: the app role's table grants, and the app role may
/// `SET ROLE` to it.
async fn root_role(admin: &mut PgConnection, ds: &Dataset) -> Result<()> {
    let (root, app) = (schema::ROOT_ROLE, db::APP_ROLE);
    let mut schemas: Vec<String> = ds
        .tenants
        .iter()
        .map(|t| format!("\"t_{}\"", t.id.simple()))
        .collect();
    schemas.extend(["public".to_owned(), "kn_data".to_owned()]);
    let schemas = schemas.join(", ");
    let sql = format!(
        "DO $$ BEGIN IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = '{root}') THEN \
           CREATE ROLE {root} NOLOGIN NOSUPERUSER NOBYPASSRLS; END IF; END $$; \
         GRANT {root} TO {app}; \
         GRANT USAGE ON SCHEMA {schemas} TO {root}; \
         GRANT SELECT, INSERT, UPDATE, DELETE ON ALL TABLES IN SCHEMA {schemas} TO {root}"
    );
    admin.execute(sqlx::raw_sql(AssertSqlSafe(sql))).await?;
    Ok(())
}

/// Replaces `org_node_reach` on every tree-scoped table (`None`: drops it, the baseline).
pub async fn set_policy(ds: &Dataset, form: Option<(Reach, Fast)>, permissive: bool) -> Result<()> {
    let mut admin = db::admin(&ds.db).await?;
    root_role(&mut admin, ds).await?;
    db::ROOT_ROLE_BINDING.store(
        matches!(form, Some((_, Fast::F2))),
        std::sync::atomic::Ordering::Relaxed,
    );
    admin.execute(sqlx::raw_sql("SET ROLE kn_platform")).await?;
    for t in tree_scoped(ds) {
        admin
            .execute(sqlx::raw_sql(AssertSqlSafe(schema::drop_policy(&t))))
            .await?;
        // C6: the init-plan tenant_isolation beside a reach policy; today's form without one.
        for stmt in schema::tenant_policy(
            &t,
            form.is_some() && std::env::var("P9_C6").as_deref() != Ok("0"),
        ) {
            admin.execute(sqlx::raw_sql(AssertSqlSafe(stmt))).await?;
        }
        if let Some((r, f)) = form {
            admin
                .execute(sqlx::raw_sql(AssertSqlSafe(schema::policy(
                    &t, r, f, permissive,
                ))))
                .await?;
        }
    }
    Ok(())
}

/// One record as the oracle sees it.
#[derive(Clone, Debug)]
pub struct Rec {
    pub id: Uuid,
    pub created_us: i64,
    pub node: Uuid,
    pub name: String,
    pub status: String,
    pub cents: i64,
}

/// The oracle: the parent pointers and the raw rows, read as `kn_platform` (no policy), the
/// reach computed by walking the pointers.
pub struct Oracle {
    pub tenant: Uuid,
    pub tree: Tree,
    pub idx: HashMap<Uuid, usize>,
    pub recs: Vec<Rec>,
}

impl Oracle {
    pub async fn read(tenant: Uuid) -> Result<Self> {
        let mut admin = db::admin(DB).await?;
        let tree = read_tree(&mut admin, tenant).await?;
        let rows = sqlx::query(AssertSqlSafe(format!(
            "SELECT id, (extract(epoch FROM created_at) * 1000000)::bigint, org_node_id, name, status, \
             (amount * 100)::bigint FROM {}",
            records_table(tenant)
        )))
        .fetch_all(&mut admin)
        .await?;
        let recs = rows
            .iter()
            .map(|r| Rec {
                id: r.get(0),
                created_us: r.get(1),
                node: r.get(2),
                name: r.get(3),
                status: r.get(4),
                cents: r.get(5),
            })
            .collect();
        let idx = tree.index();
        Ok(Self {
            tenant,
            tree,
            idx,
            recs,
        })
    }

    pub fn reach(&self, node: Uuid) -> HashSet<Uuid> {
        match self.idx.get(&node) {
            Some(&n) => self
                .tree
                .subtree(n)
                .into_iter()
                .map(|i| self.tree.ids[i])
                .collect(),
            None => HashSet::new(),
        }
    }

    pub fn rows(&self, node: Uuid, filter: &Option<Filter>) -> Vec<&Rec> {
        let reach = self.reach(node);
        let mut v: Vec<&Rec> = self
            .recs
            .iter()
            .filter(|r| reach.contains(&r.node))
            .filter(|r| match filter {
                Some(f) => {
                    r.status == f.status
                        && r.name.to_lowercase().contains(&f.contains.to_lowercase())
                }
                None => true,
            })
            .collect();
        v.sort_by_key(|r| (r.created_us, r.id));
        v
    }

    /// Pairs `(a, b)` where neither is an ancestor of the other, about a third of them above depth 4.
    pub fn sibling_pairs(&self, n: usize, rng: &mut ChaCha8Rng) -> Vec<(Uuid, Uuid)> {
        let shallow: Vec<usize> = (0..self.tree.len())
            .filter(|&i| (1..4).contains(&self.tree.depth[i]))
            .collect();
        let all: Vec<usize> = (1..self.tree.len()).collect();
        let mut out = Vec::new();
        while out.len() < n {
            let pool = if out.len() % 3 == 0 { &shallow } else { &all };
            let a = *pool.choose(rng).unwrap();
            let b = *pool.choose(rng).unwrap();
            if self.tree.is_ancestor_or_self(a, b) || self.tree.is_ancestor_or_self(b, a) {
                continue;
            }
            out.push((self.tree.ids[a], self.tree.ids[b]));
        }
        out
    }
}

/// How a statement is scoped: the configuration of §2.3.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cfg {
    /// The policy and no app predicate.
    P,
    PA1,
    PA2,
    /// `predicate_only_tx` (RLS off) with A1 or A2.
    OnlyA1,
    OnlyA2,
    /// `predicate_only_tx` with no predicate: the negative control of R14.
    OnlyNone,
}

impl Cfg {
    pub fn rls_off(self) -> bool {
        matches!(self, Cfg::OnlyA1 | Cfg::OnlyA2 | Cfg::OnlyNone)
    }
}

pub async fn begin(
    conn: &mut PgConnection,
    cfg: Cfg,
    tenant: Uuid,
    node: NodeBinding,
) -> Result<()> {
    if cfg.rls_off() {
        db::begin_predicate_only(conn, tenant).await
    } else {
        db::begin(conn, tenant, node, false).await
    }
}

/// The app predicate of `cfg` at `node`, read inside the open transaction (A2's lookup).
pub async fn pred(conn: &mut PgConnection, cfg: Cfg, tenant: Uuid, node: Uuid) -> Result<Pred> {
    let (reach, _) = form();
    Ok(match cfg {
        Cfg::P | Cfg::OnlyNone => Pred::None,
        Cfg::PA1 | Cfg::OnlyA1 => Pred::Sub {
            reach,
            tenant,
            node,
        },
        Cfg::PA2 | Cfg::OnlyA2 => a2(conn, reach, tenant, node, k()).await?,
    })
}

/// A2: nothing at root, the bound array up to `k` nodes, A1 above.
pub async fn a2(
    conn: &mut PgConnection,
    reach: Reach,
    tenant: Uuid,
    node: Uuid,
    k: i64,
) -> Result<Pred> {
    if node == tenant {
        return Ok(Pred::None);
    }
    let ids = queries::reach_ids(conn, tenant, node, k).await?;
    Ok(if ids.len() as i64 > k {
        Pred::Sub {
            reach,
            tenant,
            node,
        }
    } else {
        Pred::Arr(ids)
    })
}

/// The search scope of a configuration at a node, S1 or S2.
/// S2 always reads `search_document_node` (its own policy). S1 at root with no predicate is
/// today's whole-tenant search; elsewhere it confines by the records' `IN` subquery.
pub fn search_scope(s2: bool, cfg: Cfg, root: bool, pred: &Pred) -> SearchScope {
    if s2 {
        SearchScope::S2(pred.clone())
    } else if root && pred.is_none() && !cfg.rls_off() {
        SearchScope::Tenant
    } else {
        SearchScope::S1(pred.clone())
    }
}

fn ids(rows: &[sqlx::postgres::PgRow]) -> Vec<Uuid> {
    rows.iter().map(queries::row_id).collect()
}

/// Q1–Q7 at `node` under `cfg`, each compared with the oracle (R1, R2, R3, R14, R15).
pub async fn check_reads(
    conn: &mut PgConnection,
    o: &Oracle,
    words: &[String],
    cfg: Cfg,
    node: Uuid,
) -> Result<()> {
    let t = o.tenant;
    let root = node == t;
    begin(conn, cfg, t, NodeBinding::Node(node)).await?;
    let r = check_reads_in(conn, o, words, cfg, node, root).await;
    db::rollback(conn).await?;
    r.map_err(|e| anyhow::anyhow!("{cfg:?} at {node}: {e:#}"))
}

async fn check_reads_in(
    conn: &mut PgConnection,
    o: &Oracle,
    words: &[String],
    cfg: Cfg,
    node: Uuid,
    root: bool,
) -> Result<()> {
    let t = o.tenant;
    let p = pred(conn, cfg, t, node).await?;
    let expect = o.rows(node, &None);
    // Q1: pages 1 and 20, the cursor page after page 20.
    for (offset, what) in [(0i64, "Q1 page 1"), (950, "Q1 page 20")] {
        let rows = queries::page("", t, Order::Default, &None, &p, 50, offset)
            .build()
            .fetch_all(&mut *conn)
            .await?;
        let want: Vec<Uuid> = expect
            .iter()
            .skip(offset as usize)
            .take(50)
            .map(|r| r.id)
            .collect();
        ensure!(
            ids(&rows) == want,
            "{what}: {} rows, want {}",
            rows.len(),
            want.len()
        );
    }
    if expect.len() >= 1000 {
        let last = expect[999];
        let after = (
            timestamp(
                last.created_us.div_euclid(1_000_000),
                last.created_us.rem_euclid(1_000_000) as u32,
            ),
            last.id,
        );
        let rows = queries::cursor_page("", t, &after, &p, 51)
            .build()
            .fetch_all(&mut *conn)
            .await?;
        let want: Vec<Uuid> = expect.iter().skip(1000).take(51).map(|r| r.id).collect();
        ensure!(ids(&rows) == want, "Q1 cursor page");
    }
    // Q2: -amount.
    let rows = queries::page("", t, Order::AmountDesc, &None, &p, 50, 0)
        .build()
        .fetch_all(&mut *conn)
        .await?;
    let mut by_amount = expect.clone();
    by_amount.sort_by_key(|r| std::cmp::Reverse((r.cents, r.id)));
    let want: Vec<Uuid> = by_amount.iter().take(50).map(|r| r.id).collect();
    ensure!(ids(&rows) == want, "Q2");
    // Q3 and Q4.
    let filter = Some(Filter {
        status: "open".into(),
        contains: words[3].clone(),
    });
    let fexpect = o.rows(node, &filter);
    let rows = queries::page("", t, Order::Default, &filter, &p, 50, 0)
        .build()
        .fetch_all(&mut *conn)
        .await?;
    let want: Vec<Uuid> = fexpect.iter().take(50).map(|r| r.id).collect();
    ensure!(ids(&rows) == want, "Q3");
    let n: i64 = queries::count("", t, &None, &p)
        .build_query_scalar()
        .fetch_one(&mut *conn)
        .await?;
    ensure!(
        n as usize == expect.len(),
        "Q4 count {n}, want {}",
        expect.len()
    );
    let n: i64 = queries::count("", t, &filter, &p)
        .build_query_scalar()
        .fetch_one(&mut *conn)
        .await?;
    ensure!(
        n as usize == fexpect.len(),
        "Q4 filtered count {n}, want {}",
        fexpect.len()
    );
    // Q5.
    let groups: Vec<String> = queries::aggregate("", t, &p)
        .build_query_scalar()
        .fetch_all(&mut *conn)
        .await?;
    let mut got = BTreeMap::new();
    for g in groups {
        let v: serde_json::Value = serde_json::from_str(&g)?;
        let sum: rust_decimal::Decimal = v["sum0"].as_str().unwrap().parse()?;
        got.insert(
            v["k0"].as_str().unwrap().to_owned(),
            (
                v["count"].as_i64().unwrap(),
                (sum * rust_decimal::Decimal::from(100)).trunc().to_string(),
            ),
        );
    }
    let mut want = BTreeMap::new();
    for r in &expect {
        let e = want.entry(r.status.clone()).or_insert((0i64, 0i64));
        e.0 += 1;
        e.1 += r.cents;
    }
    let want: BTreeMap<String, (i64, String)> = want
        .into_iter()
        .map(|(k, (c, s))| (k, (c, s.to_string())))
        .collect();
    ensure!(got == want, "Q5 {got:?} want {want:?}");
    // Q6: S1 and S2, and the labels re-check.
    let (a, b) = (&words[5], &words[6]);
    let q = queries::tsquery_text(&[a, b]);
    let hits: HashSet<Uuid> = expect
        .iter()
        .filter(|r| r.name.split(' ').any(|w| w == a || w == b))
        .map(|r| r.id)
        .collect();
    for s2 in [false, true] {
        let scope = search_scope(s2, cfg, root, &p);
        let rows = queries::search("", t, &q, &scope)
            .build()
            .fetch_all(&mut *conn)
            .await?;
        let got: Vec<Uuid> = rows.iter().map(|r| r.get::<Uuid, _>(1)).collect();
        ensure!(
            got.len() == hits.len().min(100),
            "Q6 S2={s2}: {} hits, want {}",
            got.len(),
            hits.len().min(100)
        );
        ensure!(
            got.iter().all(|id| hits.contains(id)),
            "Q6 S2={s2}: a hit out of reach"
        );
        if !got.is_empty() {
            let labels = queries::labels("", t, &got, &p)
                .build()
                .fetch_all(&mut *conn)
                .await?;
            ensure!(labels.len() == got.len(), "Q6 labels");
        }
    }
    // Q7: one record in reach, one out.
    if let Some(r) = expect.first() {
        let rows = queries::get("", t, r.id, &p)
            .build()
            .fetch_all(&mut *conn)
            .await?;
        ensure!(rows.len() == 1, "Q7 in reach");
    }
    let reach = o.reach(node);
    if let Some(r) = o.recs.iter().find(|r| !reach.contains(&r.node)) {
        let rows = queries::get("", t, r.id, &p)
            .build()
            .fetch_all(&mut *conn)
            .await?;
        ensure!(rows.is_empty(), "Q7 out of reach");
    }
    Ok(())
}

/// R1 over `pairs` seeded pairs of `tenant`, under each of `cfgs`.
pub async fn sibling_never_visible(
    conn: &mut PgConnection,
    ds: &Dataset,
    label: &str,
    cfgs: &[Cfg],
    seed: u64,
) -> Result<usize> {
    let t = ds.tenant(label).id;
    let o = Oracle::read(t).await?;
    let mut rng = ChaCha8Rng::seed_from_u64(seed);
    let pairs = o.sibling_pairs(pairs(), &mut rng);
    let mut checked = 0;
    for (a, b) in &pairs {
        // b's subtree must hold rows for the check to mean anything; the oracle's equality
        // already excludes them.
        let _ = b;
        for &cfg in cfgs {
            check_reads(conn, &o, &ds.words, cfg, *a).await?;
            checked += 1;
        }
    }
    Ok(checked)
}

/// Runs `f` and returns the SQLSTATE it failed with.
pub async fn fails_with<T>(
    f: impl std::future::Future<Output = sqlx::Result<T>>,
) -> Result<String> {
    match f.await {
        Ok(_) => bail!("succeeded"),
        Err(e) => Ok(db::sqlstate_of(&e).unwrap_or_else(|| format!("{e}"))),
    }
}

pub fn rng(seed: u64) -> ChaCha8Rng {
    ChaCha8Rng::seed_from_u64(seed)
}

pub fn random_uuid(rng: &mut ChaCha8Rng) -> Uuid {
    let b: [u8; 16] = rng.random();
    uuid::Builder::from_random_bytes(b).into_uuid()
}
