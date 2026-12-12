//! The data set (spec §2.2): provisioning, the seeded generator, the load by `COPY`, and the
//! manifest the bench and the tests read (`results/dataset-<db>.json`).

use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;

use anyhow::Result;
use rand::seq::{IndexedRandom, SliceRandom};
use rand::{Rng, SeedableRng};
use rand_chacha::ChaCha8Rng;
use serde::{Deserialize, Serialize};
use sqlx::{AssertSqlSafe, Executor, PgConnection, Row};
use uuid::Uuid;

use crate::db::{self, APP_PASSWORD, APP_ROLE};
use crate::schema::{self, COLLECTION_ID, NAME_FIELD_ID, records_table};
use crate::tree::{self, Tree, uuid_from};

pub const STATUSES: [&str; 8] = [
    "draft", "open", "pending", "approved", "shipped", "billed", "closed", "void",
];
pub const WORDS: usize = 1000;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Dataset {
    pub db: String,
    pub seed: u64,
    pub words: Vec<String>,
    pub tenants: Vec<TenantData>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TenantData {
    pub label: String,
    pub id: Uuid,
    pub nodes: usize,
    pub max_depth: u16,
    pub records: usize,
    /// The whole tenant's 1000th row in the default order: the baseline's cursor.
    pub cursor_after: Option<(String, Uuid)>,
    pub points: Vec<Point>,
}

/// A reach point (§2.2).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Point {
    pub label: String,
    pub node: Uuid,
    pub depth: u16,
    pub subtree_nodes: usize,
    pub records: usize,
    /// Records in reach and out of reach, for Q7 and Q8.
    pub in_ids: Vec<Uuid>,
    pub out_ids: Vec<Uuid>,
    /// Nodes in reach, for Q8's node update.
    pub nodes_in_reach: Vec<Uuid>,
    /// The reach's 1000th row in the default order: Q1's cursor after page 20.
    pub cursor_after: Option<(String, Uuid)>,
}

impl Dataset {
    pub fn path(db: &str) -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!("results/dataset-{db}.json"))
    }

    pub fn read(db: &str) -> Result<Self> {
        Ok(serde_json::from_slice(&std::fs::read(Self::path(db))?)?)
    }

    pub fn tenant(&self, label: &str) -> &TenantData {
        self.tenants
            .iter()
            .find(|t| t.label == label)
            .expect("tenant")
    }
}

pub fn words(rng: &mut ChaCha8Rng) -> Vec<String> {
    const C: &[u8] = b"bcdfghjklmnprstvz";
    const V: &[u8] = b"aeiou";
    let mut set = BTreeSet::new();
    while set.len() < WORDS {
        let w: String = (0..3)
            .flat_map(|_| {
                [
                    *C.choose(rng).unwrap() as char,
                    *V.choose(rng).unwrap() as char,
                ]
            })
            .collect();
        set.insert(w);
    }
    let mut v: Vec<String> = set.into_iter().collect();
    v.shuffle(rng);
    v
}

/// Days since 1970-01-01 to a civil date (Howard Hinnant's algorithm).
fn civil(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// A timestamp text from Unix seconds and microseconds.
pub fn timestamp(secs: i64, micros: u32) -> String {
    let (y, m, d) = civil(secs.div_euclid(86_400));
    let s = secs.rem_euclid(86_400);
    format!(
        "{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02}.{micros:06}+00",
        s / 3600,
        (s / 60) % 60,
        s % 60
    )
}

/// 2025-01-01 and two years after.
const T0: i64 = 1_735_689_600;
const SPAN: i64 = 2 * 365 * 86_400;

pub fn random_record(
    rng: &mut ChaCha8Rng,
    words: &[String],
    node: Uuid,
) -> crate::queries::NewRecord {
    let name = (0..3)
        .map(|_| words.choose(rng).unwrap().as_str())
        .collect::<Vec<_>>()
        .join(" ");
    crate::queries::NewRecord {
        id: uuid_from(rng),
        created_at: timestamp(
            T0 + rng.random_range(0..SPAN),
            rng.random_range(0..1_000_000),
        ),
        name,
        status: STATUSES.choose(rng).unwrap().to_string(),
        amount: format!(
            "{}.{:02}",
            rng.random_range(0..10_000),
            rng.random_range(0..100)
        ),
        node,
    }
}

/// Sizes of one load.
#[derive(Clone, Copy, Debug)]
pub struct Sizes {
    pub nodes: usize,
    pub records: usize,
    pub noise_nodes: usize,
    pub noise_records: usize,
}

pub async fn provision(db: &str) -> Result<()> {
    let mut admin = db::admin("kn_test").await?;
    admin
        .execute(sqlx::raw_sql(AssertSqlSafe(format!(
            "DROP DATABASE IF EXISTS {db} WITH (FORCE)"
        ))))
        .await?;
    admin
        .execute(sqlx::raw_sql(AssertSqlSafe(format!(
            "CREATE DATABASE {db} OWNER kn_platform"
        ))))
        .await?;
    let exists: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = $1)")
            .bind(APP_ROLE)
            .fetch_one(&mut admin)
            .await?;
    if !exists {
        admin
            .execute(sqlx::raw_sql(AssertSqlSafe(format!(
                "CREATE ROLE {APP_ROLE} LOGIN NOINHERIT NOSUPERUSER NOBYPASSRLS PASSWORD '{APP_PASSWORD}'; \
                 GRANT kn_platform TO {APP_ROLE}"
            ))))
            .await?;
    }
    Ok(())
}

async fn copy(conn: &mut PgConnection, statement: &str, data: String) -> Result<()> {
    let mut c = conn.copy_in_raw(statement).await?;
    c.send(data.into_bytes()).await?;
    c.finish().await?;
    Ok(())
}

/// One tenant's tree, records and search documents.
async fn load_tenant(
    conn: &mut PgConnection,
    label: &str,
    t: &Tree,
    spread: &[usize],
    rng: &mut ChaCha8Rng,
    words: &[String],
) -> Result<()> {
    let tenant = t.ids[0];
    let schema_name = format!("t_{}", tenant.simple());
    sqlx::query(
        "INSERT INTO tenant (id, slug, data_schema, updated_at) VALUES ($1, $2, $3, now())",
    )
    .bind(tenant)
    .bind(label)
    .bind(&schema_name)
    .execute(&mut *conn)
    .await?;
    for stmt in schema::records_ddl(tenant) {
        conn.execute(sqlx::raw_sql(AssertSqlSafe(stmt))).await?;
    }
    let mut nodes = String::new();
    for i in 0..t.len() {
        let parent = t.parent[i]
            .map(|p| t.ids[p].to_string())
            .unwrap_or_else(|| "\\N".into());
        nodes.push_str(&format!("{tenant}\t{}\t{parent}\n", t.ids[i]));
    }
    copy(
        conn,
        "COPY org_node (tenant_id, id, parent_id) FROM STDIN",
        nodes,
    )
    .await?;
    let mut closure = String::new();
    for (a, d, k) in t.closure() {
        closure.push_str(&format!("{tenant}\t{}\t{}\t{k}\n", t.ids[a], t.ids[d]));
    }
    copy(
        conn,
        "COPY org_node_closure (tenant_id, ancestor_id, descendant_id, depth) FROM STDIN",
        closure,
    )
    .await?;
    let table = records_table(tenant);
    let stmt = format!(
        "COPY {table} (id, tenant_id, created_at, updated_at, name, status, amount, org_node_id) FROM STDIN"
    );
    for chunk in spread.chunks(100_000) {
        let mut rows = String::new();
        for &n in chunk {
            let r = random_record(rng, words, t.ids[n]);
            rows.push_str(&format!(
                "{}\t{tenant}\t{}\t{}\t{}\t{}\t{}\t{}\n",
                r.id, r.created_at, r.created_at, r.name, r.status, r.amount, r.node
            ));
        }
        copy(conn, &stmt, rows).await?;
    }
    for (target, node_col, node_val) in [
        ("kn_data.search_document", "", ""),
        (
            "kn_data.search_document_node",
            ", org_node_id",
            ", t.org_node_id",
        ),
    ] {
        conn.execute(sqlx::raw_sql(AssertSqlSafe(format!(
            "INSERT INTO {target} (id, tenant_id, collection_id, record_id, field_id, config, tsv{node_col}, created_at, updated_at) \
             SELECT gen_random_uuid(), t.tenant_id, '{COLLECTION_ID}', t.id, '{NAME_FIELD_ID}', 'simple', \
             to_tsvector('simple', t.name){node_val}, t.created_at, t.updated_at FROM {table} t"
        ))))
        .await?;
    }
    conn.execute(sqlx::raw_sql(AssertSqlSafe(format!(
        "GRANT USAGE ON SCHEMA \"{schema_name}\" TO {APP_ROLE}; \
         GRANT SELECT, INSERT, UPDATE, DELETE ON ALL TABLES IN SCHEMA \"{schema_name}\" TO {APP_ROLE}"
    ))))
    .await?;
    Ok(())
}

/// Picks reach points and their samples (§2.2), reading the loaded rows as `kn_platform`.
async fn points(
    conn: &mut PgConnection,
    label: &str,
    t: &Tree,
    spread: &[usize],
    rng: &mut ChaCha8Rng,
) -> Result<TenantData> {
    let tenant = t.ids[0];
    let mut per_node = vec![0usize; t.len()];
    for &n in spread {
        per_node[n] += 1;
    }
    let subtree_records = |n: usize| t.subtree(n).iter().map(|&i| per_node[i]).sum::<usize>();
    let total = spread.len();
    let mut chosen: Vec<(String, usize)> = vec![("root".into(), 0)];
    let leaves = t.leaves();
    if label == "T-bal" {
        let mid = (0..t.len()).find(|&i| t.depth[i] == 2).unwrap();
        chosen.push(("mid".into(), mid));
        let mut ls: Vec<usize> = leaves
            .iter()
            .copied()
            .filter(|&l| per_node[l] > 0)
            .collect();
        ls.sort_by_key(|&l| (per_node[l], t.ids[l]));
        chosen.push(("leaf".into(), ls[ls.len() / 2]));
    } else {
        let heavy = *t.children[0]
            .iter()
            .max_by_key(|&&c| t.subtree(c).len())
            .unwrap();
        chosen.push(("mid-heavy".into(), heavy));
        let light = (0..t.len())
            .filter(|&i| t.depth[i] == 3)
            .min_by_key(|&i| (subtree_records(i) as i64 - (total / 100) as i64).abs())
            .unwrap();
        chosen.push(("mid-light".into(), light));
        let max_leaf = *leaves.iter().max_by_key(|&&l| per_node[l]).unwrap();
        chosen.push(("leaf-max".into(), max_leaf));
        let empty_leaf = *leaves.iter().find(|&&l| per_node[l] == 0).unwrap();
        chosen.push(("leaf-none".into(), empty_leaf));
    }
    let table = records_table(tenant);
    let mut out = Vec::new();
    for (name, n) in chosen {
        let sub: Vec<Uuid> = t.subtree(n).iter().map(|&i| t.ids[i]).collect();
        let in_ids: Vec<Uuid> = sqlx::query_scalar(AssertSqlSafe(format!(
            "SELECT id FROM {table} WHERE org_node_id = ANY($1) ORDER BY random() LIMIT 200"
        )))
        .bind(&sub)
        .fetch_all(&mut *conn)
        .await?;
        let out_ids: Vec<Uuid> = sqlx::query_scalar(AssertSqlSafe(format!(
            "SELECT id FROM {table} WHERE NOT (org_node_id = ANY($1)) ORDER BY random() LIMIT 200"
        )))
        .bind(&sub)
        .fetch_all(&mut *conn)
        .await?;
        let cursor = sqlx::query(AssertSqlSafe(format!(
            "SELECT created_at::text, id FROM {table} WHERE org_node_id = ANY($1) ORDER BY created_at, id OFFSET 999 LIMIT 1"
        )))
        .bind(&sub)
        .fetch_optional(&mut *conn)
        .await?
        .map(|r| (r.get::<String, _>(0), r.get::<Uuid, _>(1)));
        let mut nodes_in_reach = sub.clone();
        nodes_in_reach.shuffle(rng);
        nodes_in_reach.truncate(200);
        out.push(Point {
            label: name,
            node: t.ids[n],
            depth: t.depth[n],
            subtree_nodes: sub.len(),
            records: subtree_records(n),
            in_ids,
            out_ids,
            nodes_in_reach,
            cursor_after: cursor,
        });
    }
    let cursor = sqlx::query(AssertSqlSafe(format!(
        "SELECT created_at::text, id FROM {table} ORDER BY created_at, id OFFSET 999 LIMIT 1"
    )))
    .fetch_optional(&mut *conn)
    .await?
    .map(|r| (r.get::<String, _>(0), r.get::<Uuid, _>(1)));
    Ok(TenantData {
        label: label.into(),
        id: tenant,
        nodes: t.len(),
        max_depth: t.max_depth(),
        records: total,
        cursor_after: cursor,
        points: out,
    })
}

/// Provisions `db` and loads the three tenants; writes the manifest.
pub async fn load(db: &str, seed: u64, sizes: Sizes) -> Result<Dataset> {
    provision(db).await?;
    let mut conn = db::admin(db).await?;
    conn.execute(sqlx::raw_sql("SET ROLE kn_platform")).await?;
    conn.execute(sqlx::raw_sql(schema::PUBLIC_SQL)).await?;
    conn.execute(sqlx::raw_sql(AssertSqlSafe(format!(
        "GRANT USAGE ON SCHEMA public, kn_data TO {APP_ROLE}; \
         GRANT SELECT, INSERT, UPDATE, DELETE ON ALL TABLES IN SCHEMA public, kn_data TO {APP_ROLE}"
    ))))
    .await?;
    let mut rng = ChaCha8Rng::seed_from_u64(seed);
    let words = words(&mut rng);
    let mut tenants = Vec::new();
    let mut trees: HashMap<String, (Tree, Vec<usize>)> = HashMap::new();
    for label in ["T-bal", "T-skew", "T-noise"] {
        let root = uuid_from(&mut rng);
        let (t, spread) = match label {
            "T-bal" => {
                let t = tree::balanced(root, sizes.nodes, &mut rng);
                let s = tree::spread_balanced(&t, sizes.records, &mut rng);
                (t, s)
            }
            "T-skew" => {
                let t = tree::skewed(root, sizes.nodes, &mut rng);
                let s = tree::spread_zipf(&t, sizes.records, 1.1, &mut rng);
                (t, s)
            }
            _ => {
                let t = tree::noise(root, sizes.noise_nodes, &mut rng);
                let s: Vec<usize> = (0..sizes.noise_records)
                    .map(|_| rng.random_range(0..t.len()))
                    .collect();
                (t, s)
            }
        };
        eprintln!(
            "load {db} {label}: {} nodes, {} records",
            t.len(),
            spread.len()
        );
        load_tenant(&mut conn, label, &t, &spread, &mut rng, &words).await?;
        trees.insert(label.into(), (t, spread));
    }
    conn.execute(sqlx::raw_sql("RESET ROLE")).await?;
    conn.execute(sqlx::raw_sql("VACUUM ANALYZE")).await?;
    conn.execute(sqlx::raw_sql("SET ROLE kn_platform")).await?;
    for label in ["T-bal", "T-skew"] {
        let (t, s) = &trees[label];
        tenants.push(points(&mut conn, label, t, s, &mut rng).await?);
    }
    let (t, s) = &trees["T-noise"];
    tenants.push(TenantData {
        label: "T-noise".into(),
        id: t.ids[0],
        nodes: t.len(),
        max_depth: t.max_depth(),
        records: s.len(),
        cursor_after: None,
        points: vec![],
    });
    let ds = Dataset {
        db: db.into(),
        seed,
        words,
        tenants,
    };
    std::fs::create_dir_all(Dataset::path(db).parent().unwrap())?;
    std::fs::write(Dataset::path(db), serde_json::to_vec_pretty(&ds)?)?;
    Ok(ds)
}

/// The tree of `tenant` as the database holds it now, read as `kn_platform` (the oracle's input:
/// parent pointers only).
pub async fn read_tree(conn: &mut PgConnection, tenant: Uuid) -> Result<Tree> {
    let rows: Vec<(Uuid, Option<Uuid>)> =
        sqlx::query_as("SELECT id, parent_id FROM org_node WHERE tenant_id = $1")
            .bind(tenant)
            .fetch_all(&mut *conn)
            .await?;
    Ok(Tree::from_parents(tenant, &rows))
}
