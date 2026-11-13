//! Database timeouts from settings (spec p1/04 C17; spec p1/02 Q4): kn-db asks at every
//! `BEGIN`. A tenant transaction takes `db.tenant-tx.statement-timeout-ms` from the tenant's
//! cached snapshot when there is one (memory only), else from the platform layer: the settings
//! loader's own transactions never wait on a tenant snapshot.

use std::sync::{Arc, OnceLock};
use std::time::Duration;

use kn_db::{DbOptions, TenantScope, Timeouts, TxTimeouts};
use kn_settings::{Settings, View};

/// `statement_timeout` of tenant transactions.
pub const TENANT_STATEMENT_KEY: &str = "db.tenant-tx.statement-timeout-ms";
/// `statement_timeout` of platform transactions.
pub const PLATFORM_STATEMENT_KEY: &str = "db.platform-tx.statement-timeout-ms";
/// `idle_in_transaction_session_timeout` of every transaction.
pub const IDLE_KEY: &str = "db.idle-in-transaction-timeout-ms";
/// How long a `BEGIN` waits for a pooled connection.
pub const ACQUIRE_KEY: &str = "db.pool.acquire-timeout-ms";
/// The migrate job's `lock_timeout`.
pub const MIGRATE_LOCK_KEY: &str = "db.migrate.lock-timeout-ms";

/// [`TxTimeouts`] read from settings. Built before the [`Settings`] it reads (the settings load
/// through the same pool), then [`SettingsTimeouts::bind`]; until then, and for any key the
/// registry lacks, the pool's [`DbOptions`].
#[derive(Clone, Debug)]
pub struct SettingsTimeouts {
    defaults: DbOptions,
    settings: Arc<OnceLock<Settings>>,
}

impl SettingsTimeouts {
    /// Timeouts falling back to `defaults`.
    pub fn new(defaults: DbOptions) -> Self {
        Self {
            defaults,
            settings: Arc::new(OnceLock::new()),
        }
    }

    /// Reads `settings` from now on. A second call is ignored.
    pub fn bind(&self, settings: Settings) {
        let _ = self.settings.set(settings);
    }

    fn timeouts(&self, view: &View, statement_key: &str, statement_default: Duration) -> Timeouts {
        Timeouts {
            acquire: view.millis_or(ACQUIRE_KEY, self.defaults.acquire_timeout),
            statement: view.millis_or(statement_key, statement_default),
            idle_in_transaction: view.millis_or(IDLE_KEY, self.defaults.idle_in_transaction_timeout),
        }
    }
}

impl TxTimeouts for SettingsTimeouts {
    fn tenant(&self, scope: &TenantScope) -> Timeouts {
        match self.settings.get() {
            Some(settings) => {
                let view = settings
                    .cached_tenant(scope.id())
                    .unwrap_or_else(|| settings.platform());
                self.timeouts(&view, TENANT_STATEMENT_KEY, self.defaults.tenant_statement_timeout)
            }
            None => self.defaults.tenant(scope),
        }
    }

    fn platform(&self, label: &'static str) -> Timeouts {
        match self.settings.get() {
            Some(settings) => self.timeouts(
                &settings.platform(),
                PLATFORM_STATEMENT_KEY,
                self.defaults.platform_statement_timeout,
            ),
            None => self.defaults.platform(label),
        }
    }
}

/// The migrate job's options: `db.migrate.lock-timeout-ms` from the platform layer once the
/// settings tables exist, else the default.
pub async fn migrate_options(database: kn_config::Database) -> DbOptions {
    migrate_options_with(database, DbOptions::default()).await
}

/// [`migrate_options`] from `defaults`.
async fn migrate_options_with(database: kn_config::Database, defaults: DbOptions) -> DbOptions {
    let db = match kn_db::Db::connect(&database, defaults.clone()) {
        Ok(db) => db,
        Err(error) => {
            tracing::warn!(%error, "connect to read the migrate settings; using the defaults");
            return defaults;
        }
    };
    let registry = crate::layers::job_registry(&db).await;
    // A `BEGIN` refused past the acquire limit leaves its connect running on the pool until the
    // pool's own limit (`kn_db::ACQUIRE_TIMEOUT_CAP`), and `close` waits for it: bound the wait.
    if tokio::time::timeout(defaults.acquire_timeout, db.close())
        .await
        .is_err()
    {
        tracing::warn!("the migrate settings pool did not close within the acquire timeout");
    }
    let view = View::new(Arc::new(registry), None);
    DbOptions {
        migrate_lock_timeout: view.millis_or(MIGRATE_LOCK_KEY, defaults.migrate_lock_timeout),
        ..defaults
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    /// A database that refuses every connection: the defaults, within the acquire limit plus the
    /// close (spec p1/04 Q14; rule 8), not kn-db's pool cap.
    #[tokio::test]
    async fn an_unreachable_database_gives_the_defaults_within_the_acquire_limit() {
        let database = kn_config::DatabaseBootstrap::from_vars([("DATABASE_URL", "postgres://kn@127.0.0.1:9/kn")])
            .unwrap()
            .database;
        let defaults = DbOptions {
            acquire_timeout: Duration::from_millis(500),
            ..DbOptions::default()
        };
        let started = std::time::Instant::now();
        let options = migrate_options_with(database, defaults.clone()).await;
        let took = started.elapsed();
        assert_eq!(options, defaults);
        assert!(took < defaults.acquire_timeout * 4, "migrate options took {took:?}");
    }
}
