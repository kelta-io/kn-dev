//! Connections and the binding (spec §2.1, §2.3): the cluster of `scripts/test-db.sh up`, an app
//! role without `BYPASSRLS` (NOINHERIT member of `kn_platform`, as kn-db's test databases have
//! it), and the one-message `BEGIN` with the node setting.

use std::sync::atomic::{AtomicBool, Ordering};

use std::time::Duration;

use anyhow::{Context, Result};
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use sqlx::{AssertSqlSafe, Connection, Executor, PgConnection, PgPool};
use uuid::Uuid;

pub const APP_ROLE: &str = "p9_app";
/// The test cluster is not a secret store (kn-db's test databases derive theirs the same way).
pub const APP_PASSWORD: &str = "p9-spike-app";
pub const STATEMENT_TIMEOUT_MS: u64 = 120_000;

fn var(name: &str) -> Result<String> {
    std::env::var(name)
        .with_context(|| format!("{name} is not set: eval \"$(scripts/test-db.sh up)\""))
}

/// `postgres://postgres:<pw>@host:port` of `DATABASE_URL`.
fn admin_base() -> Result<String> {
    let url = var("DATABASE_URL")?;
    let cut = url.rfind('/').context("DATABASE_URL has no database")?;
    Ok(url[..cut].to_owned())
}

/// `host:port` of `PGBOUNCER_URL`.
fn bouncer_addr() -> Result<String> {
    let url = var("PGBOUNCER_URL")?;
    Ok(url
        .trim_start_matches("postgres://")
        .trim_end_matches('/')
        .to_owned())
}

fn direct_addr() -> Result<String> {
    let base = admin_base()?;
    Ok(base.rsplit('@').next().unwrap_or_default().to_owned())
}

pub async fn admin(db: &str) -> Result<PgConnection> {
    let url = format!("{}/{db}", admin_base()?);
    Ok(PgConnection::connect(&url)
        .await
        .with_context(|| format!("connect as postgres to {db}"))?)
}

/// The app role's pool, direct or through PgBouncer, with sqlx's statement cache on (as kn-db).
pub async fn app_pool(db: &str, bouncer: bool, max: u32) -> Result<PgPool> {
    let addr = if bouncer {
        bouncer_addr()?
    } else {
        direct_addr()?
    };
    let url = format!("postgres://{APP_ROLE}:{APP_PASSWORD}@{addr}/{db}");
    let opts: PgConnectOptions = url.parse()?;
    let opts = opts.statement_cache_capacity(100);
    Ok(PgPoolOptions::new()
        .max_connections(max)
        .min_connections(0)
        .acquire_timeout(Duration::from_secs(60))
        .connect_with(opts)
        .await
        .with_context(|| format!("connect as {APP_ROLE} to {db} (bouncer: {bouncer})"))?)
}

/// What the transaction binds as its node.
#[derive(Clone, Copy, Debug)]
pub enum NodeBinding {
    Node(Uuid),
    /// `set_config('app.current_org_node', '', true)`.
    Empty,
    /// No `set_config` for the node at all.
    Unset,
}

/// `begin_tenant` plus the node, in one message (design call 2). `snapshot`:
/// `begin_tenant_read`'s `REPEATABLE READ READ ONLY`.
/// On while the reach policy in place is F2's (`harness::set_policy` sets it): a root binding then
/// takes `schema::ROOT_ROLE`. kn-db would decide this from the node alone, in the same function.
pub static ROOT_ROLE_BINDING: AtomicBool = AtomicBool::new(false);

pub async fn begin(
    conn: &mut PgConnection,
    tenant: Uuid,
    node: NodeBinding,
    snapshot: bool,
) -> Result<()> {
    let begin = if snapshot {
        "BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY"
    } else {
        "BEGIN"
    };
    // F2 (RESULT.md → Round 3): a root binding takes the root role in the same message.
    let begin = match node {
        NodeBinding::Node(n) if n == tenant && ROOT_ROLE_BINDING.load(Ordering::Relaxed) => {
            format!("{begin}; SET LOCAL ROLE {}", crate::schema::ROOT_ROLE)
        }
        _ => begin.to_owned(),
    };
    let node = match node {
        NodeBinding::Node(n) => format!("set_config('app.current_org_node', '{n}', true), "),
        NodeBinding::Empty => "set_config('app.current_org_node', '', true), ".to_owned(),
        NodeBinding::Unset => String::new(),
    };
    // P9_PLAN_CACHE (auto, force_custom_plan, force_generic_plan): the open question of
    // RESULT.md → Round 3, whether the bench's slow cells are generic plans of its prepared
    // statements.
    let plans = match std::env::var("P9_PLAN_CACHE") {
        Ok(m) if !m.is_empty() => format!(", set_config('plan_cache_mode', '{m}', true)"),
        _ => String::new(),
    };
    let sql = format!(
        "{begin}; SELECT set_config('app.current_tenant_id', '{tenant}', true), {node}\
         set_config('statement_timeout', '{STATEMENT_TIMEOUT_MS}', true), \
         set_config('idle_in_transaction_session_timeout', '300000', true){plans}"
    );
    conn.execute(sqlx::raw_sql(AssertSqlSafe(sql))).await?;
    Ok(())
}

/// kn-db's one message without the node: the binding's cost baseline (§2.3).
pub async fn begin_without_node(conn: &mut PgConnection, tenant: Uuid) -> Result<()> {
    begin(conn, tenant, NodeBinding::Unset, false).await
}

/// `predicate_only_tx`: `kn_platform` (BYPASSRLS), RLS off, the tenant bound.
pub async fn begin_predicate_only(conn: &mut PgConnection, tenant: Uuid) -> Result<()> {
    let sql = format!(
        "BEGIN; SET LOCAL ROLE kn_platform; SELECT set_config('app.current_tenant_id', '{tenant}', true)"
    );
    conn.execute(sqlx::raw_sql(AssertSqlSafe(sql))).await?;
    Ok(())
}

pub async fn commit(conn: &mut PgConnection) -> Result<()> {
    conn.execute(sqlx::raw_sql("COMMIT")).await?;
    Ok(())
}

pub async fn rollback(conn: &mut PgConnection) -> Result<()> {
    conn.execute(sqlx::raw_sql("ROLLBACK")).await?;
    Ok(())
}

/// The SQLSTATE of an error, if it came from the database.
pub fn sqlstate(e: &anyhow::Error) -> Option<String> {
    e.downcast_ref::<sqlx::Error>()
        .and_then(|e| e.as_database_error())
        .and_then(|d| d.code().map(|c| c.into_owned()))
}

pub fn sqlstate_of(e: &sqlx::Error) -> Option<String> {
    e.as_database_error()
        .and_then(|d| d.code().map(|c| c.into_owned()))
}
