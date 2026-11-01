use std::time::Duration;

use sqlx::postgres::{PgPool, PgPoolOptions};
use sqlx::{AssertSqlSafe, PgConnection, Postgres, Transaction};

use crate::error::Result;
use crate::tenant::TenantId;

/// The Postgres setting every RLS policy reads (`current_setting(GUC_TENANT, true)`).
pub const GUC_TENANT: &str = "app.current_tenant_id";

/// Positive platform marker for the hardened bypass policy ([`crate::BypassPolicy::PlatformMarker`]).
/// `begin_platform` sets it to `on`, `begin_tenant` to `off`, both transaction-scoped.
pub const GUC_PLATFORM_SCOPE: &str = "app.platform_scope";

/// How `begin_tenant` binds the tenant. Both are transaction-scoped (`set_config(..., true)`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Binding {
    /// One simple-query message: `BEGIN; SELECT set_config(...)`. One round trip for begin and
    /// binding together. The tenant id is formatted into the SQL text, which is safe only
    /// because a [`TenantId`] renders as `[0-9a-f-]{36}` and nothing else.
    Pipelined,
    /// `BEGIN`, then `SELECT set_config($1, ...)` with a bind parameter (two round trips).
    Parameterized,
}

/// Pool settings for [`Db::connect`].
#[derive(Clone, Debug)]
pub struct DbOptions {
    pub max_connections: u32,
    pub acquire_timeout: Duration,
    pub binding: Binding,
    /// sqlx's per-connection prepared-statement cache. `0` disables named prepared statements,
    /// which PgBouncer in transaction mode needs unless `max_prepared_statements` is set there.
    pub statement_cache_capacity: usize,
    /// Only for [`crate::BypassPolicy::PlatformRole`]: a NOLOGIN `BYPASSRLS` role that
    /// `begin_platform` switches to with `SET LOCAL ROLE`. `None` = no role switch.
    pub platform_role: Option<String>,
    /// Session `statement_timeout` (rule 8: every remote call has an enforced timeout).
    pub statement_timeout: Option<Duration>,
    /// Session `idle_in_transaction_session_timeout`. A relay holds its partition lock inside an
    /// open transaction while it waits for JetStream acks; if the relay wedges, Postgres ends
    /// the transaction and frees the partition for another relay.
    pub idle_in_transaction_timeout: Option<Duration>,
    /// `application_name`, so `pg_stat_activity` tells writers from relays.
    pub application_name: Option<String>,
}

impl Default for DbOptions {
    fn default() -> Self {
        Self {
            max_connections: 10,
            acquire_timeout: Duration::from_secs(10),
            binding: Binding::Pipelined,
            statement_cache_capacity: 100,
            platform_role: None,
            statement_timeout: Some(Duration::from_secs(5)),
            idle_in_transaction_timeout: None,
            application_name: None,
        }
    }
}

/// The database handle. It owns the pool and never exposes it: the only ways to reach a
/// connection are [`begin_tenant`] and [`begin_platform`].
#[derive(Clone)]
pub struct Db {
    pool: PgPool,
    binding: Binding,
    /// Pre-rendered `BEGIN; ...` for `begin_platform` (role switch included when configured).
    platform_begin: String,
}

impl Db {
    pub async fn connect(url: &str, options: DbOptions) -> Result<Self> {
        let connect: sqlx::postgres::PgConnectOptions = url.parse()?;
        let mut connect = connect.statement_cache_capacity(options.statement_cache_capacity);
        let mut session: Vec<(&str, String)> = Vec::new();
        if let Some(t) = options.statement_timeout {
            session.push(("statement_timeout", format!("{}ms", t.as_millis())));
        }
        if let Some(t) = options.idle_in_transaction_timeout {
            session.push((
                "idle_in_transaction_session_timeout",
                format!("{}ms", t.as_millis()),
            ));
        }
        if !session.is_empty() {
            connect = connect.options(session.iter().map(|(k, v)| (*k, v.as_str())));
        }
        if let Some(name) = &options.application_name {
            connect = connect.application_name(name);
        }
        let pool = PgPoolOptions::new()
            .max_connections(options.max_connections)
            .acquire_timeout(options.acquire_timeout)
            .connect_with(connect)
            .await?;
        let mut platform_begin = String::from(
            "BEGIN; SELECT set_config('app.current_tenant_id', '', true), \
             set_config('app.platform_scope', 'on', true)",
        );
        if let Some(role) = &options.platform_role {
            // Validated identifier, rendered quoted.
            let role = crate::ident::Ident::column(role)?;
            platform_begin.push_str(&format!("; SET LOCAL ROLE {}", role.quoted()));
        }
        Ok(Self {
            pool,
            binding: options.binding,
            platform_begin,
        })
    }

    pub async fn close(&self) {
        self.pool.close().await;
    }

    /// `pg_notify(channel, '')` in its own implicit transaction, outside any tenant or
    /// platform transaction. It touches no table, so it needs no binding. Used by the writer's
    /// `after-commit` wake-up mode, where losing the notification (crash) only costs latency:
    /// the relay's poll fallback still finds the row.
    pub async fn notify(&self, channel: &str) -> Result<()> {
        sqlx::query("SELECT pg_notify($1, '')::text")
            .bind(channel)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
}

/// A transaction bound to one tenant. Every statement in it runs under that tenant's RLS
/// policies. The only constructor is [`begin_tenant`].
///
/// Not `Clone`, not `Default`, no public fields, no `Deref` to a connection and no
/// `sqlx::Executor` impl: code outside this crate cannot run SQL on it except through the
/// tenant repository functions, and cannot build one without binding.
#[must_use = "a TenantTx rolls back when dropped; call commit()"]
pub struct TenantTx {
    tx: Transaction<'static, Postgres>,
    tenant: TenantId,
}

impl TenantTx {
    pub fn tenant(&self) -> TenantId {
        self.tenant
    }

    pub async fn commit(self) -> Result<()> {
        self.tx.commit().await?;
        Ok(())
    }

    pub async fn rollback(self) -> Result<()> {
        self.tx.rollback().await?;
        Ok(())
    }

    pub(crate) fn conn(&mut self) -> &mut PgConnection {
        &mut self.tx
    }
}

/// A platform transaction: `app.current_tenant_id` is bound to the empty string (the
/// reference's `admin_bypass` key) and `app.platform_scope` to `on`, both transaction-scoped.
/// The only constructor is [`begin_platform`]. Cross-tenant work either uses this or loops
/// tenants with [`begin_tenant`]; there is no third way.
#[must_use = "a PlatformTx rolls back when dropped; call commit()"]
pub struct PlatformTx {
    tx: Transaction<'static, Postgres>,
}

impl PlatformTx {
    pub async fn commit(self) -> Result<()> {
        self.tx.commit().await?;
        Ok(())
    }

    pub async fn rollback(self) -> Result<()> {
        self.tx.rollback().await?;
        Ok(())
    }

    pub(crate) fn conn(&mut self) -> &mut PgConnection {
        &mut self.tx
    }
}

/// Begins a transaction and binds `tenant` to it before returning.
///
/// The binding is `set_config(GUC_TENANT, tenant, true)`: transaction-scoped, so it ends with
/// the transaction (commit, rollback, or the rollback sqlx queues when a `TenantTx` is dropped)
/// and survives PgBouncer transaction pooling. `app.platform_scope` is forced `off` in the same
/// statement so no leaked session value could widen a tenant transaction.
pub async fn begin_tenant(db: &Db, tenant: TenantId) -> Result<TenantTx> {
    let tx = match db.binding {
        Binding::Pipelined => {
            let rendered = tenant.to_string();
            // The only value interpolated is a TenantId, whose Display is [0-9a-f-]{36}.
            debug_assert!(
                rendered.len() == 36
                    && rendered
                        .bytes()
                        .all(|b| b == b'-' || b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            );
            let sql = format!(
                "BEGIN; SELECT set_config('{GUC_TENANT}', '{rendered}', true), \
                 set_config('{GUC_PLATFORM_SCOPE}', 'off', true)"
            );
            db.pool.begin_with(AssertSqlSafe(sql)).await?
        }
        Binding::Parameterized => {
            let mut tx = db.pool.begin().await?;
            sqlx::query(
                "SELECT set_config('app.current_tenant_id', $1, true), \
                 set_config('app.platform_scope', 'off', true)",
            )
            .bind(tenant.to_string())
            .execute(&mut *tx)
            .await?;
            tx
        }
    };
    Ok(TenantTx { tx, tenant })
}

/// Begins a platform transaction. The empty tenant setting is bound explicitly inside the
/// transaction instead of relying on whatever the pooled session happens to carry (a fresh
/// session reads NULL, which matches no policy; a recycled one reads `''`). With
/// `DbOptions::platform_role` set, the transaction also runs `SET LOCAL ROLE <role>`.
/// One round trip.
pub async fn begin_platform(db: &Db) -> Result<PlatformTx> {
    // Audited: static text plus a validated, quoted role identifier.
    let tx = db
        .pool
        .begin_with(AssertSqlSafe(db.platform_begin.clone()))
        .await?;
    Ok(PlatformTx { tx })
}
