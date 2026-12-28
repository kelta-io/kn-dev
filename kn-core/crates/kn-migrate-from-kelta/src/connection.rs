use std::fs::File;
use std::io::Read;
use std::path::Path;
use std::str::FromStr;
use std::time::Duration;

use kn_config::Secret;
use serde::{Deserialize, Deserializer};
use sqlx::postgres::{PgConnectOptions, PgPoolOptions, PgSslMode};
use sqlx::{ConnectOptions, Postgres, Row, Transaction};
use zeroize::Zeroizing;

use crate::report::Blocker;

pub(crate) mod target;

const CONNECTION_TIMEOUT: Duration = Duration::from_secs(10);

/// An operator-supplied protected descriptor binds a connection to a deployment's independently
/// recorded database identity. The descriptor must come from the approved in-cluster job, not
/// from discovery by the converter. A source restore must name its distinct cluster.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Descriptor {
    #[serde(deserialize_with = "secret_string")]
    dsn: Secret<String>,
    host: String,
    port: u16,
    database: String,
    role: String,
    cluster_name: String,
    system_identifier: String,
    database_oid: String,
    deployment_kind: String,
    production_cluster_name: String,
    release: String,
    #[serde(default)]
    distribution_sha256: Option<String>,
}

fn secret_string<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Secret<String>, D::Error> {
    String::deserialize(deserializer).map(Secret::new)
}

/// Identity is private and used only to check that the approved target is separate. Never
/// serialize or log DSNs, database credentials, cluster identifiers or database names.
pub(crate) struct SourceConnection {
    pub(crate) tx: Transaction<'static, Postgres>,
    identity: Option<DatabaseIdentity>,
}

#[derive(Clone, Eq, PartialEq)]
pub(crate) struct DatabaseIdentity {
    cluster_name: String,
    system_identifier: String,
    database_oid: String,
}

/// A descriptor or key file: 64 KiB at most.
pub(crate) fn protected_file(path: &Path, code: &'static str) -> Result<Secret<Zeroizing<Vec<u8>>>, Blocker> {
    protected_file_within(path, 65536, code)
}

#[cfg(unix)]
pub(crate) fn protected_file_within(
    path: &Path,
    limit: u64,
    code: &'static str,
) -> Result<Secret<Zeroizing<Vec<u8>>>, Blocker> {
    use std::os::unix::fs::MetadataExt;
    let file = File::open(path).map_err(|_| Blocker::new(code))?;
    let metadata = file.metadata().map_err(|_| Blocker::new(code))?;
    // Kubernetes Secret volumes may grant read access to the designated runtime group. Refuse
    // group writes, other-user access, non-files and unbounded input. Check the opened file,
    // so an atomic secret-volume symlink update cannot substitute a different checked file.
    if !metadata.is_file() || metadata.mode() & 0o027 != 0 || metadata.len() > limit {
        return Err(Blocker::new(code));
    }
    let mut bytes = Zeroizing::new(Vec::new());
    file.take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| Blocker::new(code))?;
    if bytes.len() as u64 > limit {
        return Err(Blocker::new(code));
    }
    Ok(Secret::new(bytes))
}

#[cfg(not(unix))]
pub(crate) fn protected_file_within(
    _path: &Path,
    _limit: u64,
    code: &'static str,
) -> Result<Secret<Zeroizing<Vec<u8>>>, Blocker> {
    // Protected descriptors need a verified permission model. The synthetic fixture remains
    // usable on non-Unix systems.
    Err(Blocker::new(code))
}

impl Descriptor {
    fn load(path: &Path, kind: &str, release: &str, code: &'static str) -> Result<Self, Blocker> {
        let contents = protected_file(path, code)?;
        let descriptor: Self = serde_json::from_slice(contents.expose()).map_err(|_| Blocker::new(code))?;
        if descriptor.deployment_kind != kind
            || descriptor.release != release
            || descriptor.cluster_name.is_empty()
            || descriptor.production_cluster_name.is_empty()
            || (kind == "restored-clone" && descriptor.cluster_name == descriptor.production_cluster_name)
            || descriptor.system_identifier.parse::<u64>().is_err()
            || descriptor.database_oid.parse::<u32>().is_err()
            || descriptor.host.is_empty()
            || descriptor.database.is_empty()
            || descriptor.role.is_empty()
            || descriptor.port == 0
        {
            return Err(Blocker::new(code));
        }
        Ok(descriptor)
    }

    fn identity(&self) -> DatabaseIdentity {
        DatabaseIdentity {
            cluster_name: self.cluster_name.clone(),
            system_identifier: self.system_identifier.clone(),
            database_oid: self.database_oid.clone(),
        }
    }

    fn options(&self, code: &'static str) -> Result<PgConnectOptions, Blocker> {
        let options = PgConnectOptions::from_str(self.dsn.expose()).map_err(|_| Blocker::new(code))?;
        if options.get_host() != self.host
            || options.get_port() != self.port
            || options.get_database() != Some(self.database.as_str())
            || options.get_username() != self.role
            || options.get_socket().is_some()
            || !matches!(options.get_ssl_mode(), PgSslMode::VerifyFull)
        {
            return Err(Blocker::new(code));
        }
        Ok(options
            .application_name("kn-migrate-from-kelta")
            .disable_statement_logging())
    }

    async fn verify(&self, tx: &mut Transaction<'_, Postgres>, code: &'static str) -> Result<(), Blocker> {
        // pg_control_system() is read-only and must be explicitly executable by the inspection
        // login. Its system identifier is not enough by itself for a physical restore: the
        // trusted TLS hostname and cluster_name distinguish the restored clone from production.
        let row = sqlx::query(
            "SELECT current_database()::text AS database, current_user::text AS role, \
             current_setting('cluster_name') AS cluster_name, system_identifier::text, \
             (SELECT oid::text FROM pg_catalog.pg_database WHERE datname=current_database()) AS database_oid \
             FROM pg_catalog.pg_control_system()",
        )
        .fetch_one(&mut **tx)
        .await
        .map_err(|_| Blocker::new(code))?;
        if row.get::<String, _>("database") != self.database
            || row.get::<String, _>("role") != self.role
            || row.get::<String, _>("cluster_name") != self.cluster_name
            || row.get::<String, _>("system_identifier") != self.system_identifier
            || row.get::<String, _>("database_oid") != self.database_oid
        {
            return Err(Blocker::new(code));
        }
        Ok(())
    }
}

fn fixture_options(
    variable: &str,
    database: &str,
    username: &str,
    code: &'static str,
) -> Result<PgConnectOptions, Blocker> {
    let dsn = Secret::new(std::env::var(variable).map_err(|_| Blocker::new(code))?);
    let options = PgConnectOptions::from_str(dsn.expose()).map_err(|_| Blocker::new(code))?;
    // Fixture mode is loopback-only and cannot connect to a differently named source,
    // even if that database happens to contain the same Flyway history.
    if !matches!(options.get_host(), "127.0.0.1" | "::1" | "localhost")
        || options.get_socket().is_some()
        || options.get_database() != Some(database)
        || options.get_username() != username
    {
        return Err(Blocker::new(code));
    }
    Ok(options
        .application_name("kn-migrate-from-kelta")
        .disable_statement_logging())
}

async fn snapshot(options: PgConnectOptions, code: &'static str) -> Result<Transaction<'static, Postgres>, Blocker> {
    let pool = PgPoolOptions::new()
        .max_connections(1)
        .acquire_timeout(CONNECTION_TIMEOUT)
        .connect_with(options)
        .await
        .map_err(|_| Blocker::new(code))?;
    let mut tx = pool
        .begin_with("BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY")
        .await
        .map_err(|_| Blocker::new(code))?;
    sqlx::query("SET LOCAL statement_timeout = '15s'")
        .execute(&mut *tx)
        .await
        .map_err(|_| Blocker::new(code))?;
    sqlx::query("SET LOCAL search_path = pg_catalog")
        .execute(&mut *tx)
        .await
        .map_err(|_| Blocker::new(code))?;
    Ok(tx)
}

async fn verify_reader(tx: &mut Transaction<'_, Postgres>, code: &'static str) -> Result<(), Blocker> {
    let valid: bool = sqlx::query_scalar(
        "SELECT NOT rolsuper AND rolbypassrls AND NOT rolcreaterole AND NOT rolcreatedb \
         AND NOT rolreplication AND session_user=current_user AND current_setting('transaction_read_only') = 'on' \
         FROM pg_catalog.pg_roles WHERE rolname = current_user",
    )
    .fetch_one(&mut **tx)
    .await
    .map_err(|_| Blocker::new(code))?;
    if !valid {
        return Err(Blocker::new(code));
    }
    let writable: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM pg_catalog.pg_class c JOIN pg_catalog.pg_namespace n ON n.oid=c.relnamespace \
         WHERE c.relkind IN ('r','p','f') AND n.nspname NOT IN ('pg_catalog','information_schema') \
         AND has_table_privilege(c.oid, 'INSERT,UPDATE,DELETE,TRUNCATE,TRIGGER,REFERENCES')) \
         OR EXISTS (SELECT 1 FROM pg_catalog.pg_namespace n WHERE n.nspname NOT IN ('pg_catalog','information_schema') \
         AND has_schema_privilege(n.oid,'CREATE')) OR has_database_privilege(current_database(),'CREATE')",
    )
    .fetch_one(&mut **tx)
    .await
    .map_err(|_| Blocker::new(code))?;
    if writable {
        return Err(Blocker::new("SOURCE_ROLE_NOT_READ_ONLY"));
    }
    Ok(())
}

/// Begin a repeatable-read snapshot in a single dedicated reader connection. Real rehearsal
/// connections require the protected, deployment-approved descriptor and verify its identity.
pub(crate) async fn source(
    synthetic: bool,
    descriptor: Option<&Path>,
    release: &str,
) -> Result<SourceConnection, Blocker> {
    let code = "SOURCE_CONNECTION_INVALID";
    let (mut tx, identity) = if synthetic {
        let options = fixture_options(
            "KN_MIGRATION_SOURCE_DSN",
            "kn_migration_source",
            "kn_migration_reader",
            code,
        )?;
        let mut tx = snapshot(options, code).await?;
        let valid: bool = sqlx::query_scalar(
            "SELECT current_database() = 'kn_migration_source' AND current_user = 'kn_migration_reader'",
        )
        .fetch_one(&mut *tx)
        .await
        .map_err(|_| Blocker::new(code))?;
        if !valid {
            return Err(Blocker::new(code));
        }
        (tx, None)
    } else {
        let code = "SOURCE_DESCRIPTOR_UNVERIFIED";
        let path = descriptor.ok_or_else(|| Blocker::new(code))?;
        let descriptor = Descriptor::load(path, "restored-clone", release, code)?;
        let mut tx = snapshot(descriptor.options(code)?, code).await?;
        descriptor.verify(&mut tx, code).await?;
        (tx, Some(descriptor.identity()))
    };
    verify_reader(&mut tx, code).await?;
    Ok(SourceConnection { tx, identity })
}

pub(crate) async fn target_preflight(
    synthetic: bool,
    descriptor: Option<&Path>,
    slug: &str,
    source_identity: Option<&DatabaseIdentity>,
) -> Result<(), Blocker> {
    let code = "TARGET_INVALID";
    let mut tx = if synthetic {
        let options = fixture_options(
            "KN_MIGRATION_TARGET_DSN",
            "kn_migration_target",
            "kn_migration_target_owner",
            code,
        )?;
        snapshot(options, code).await?
    } else {
        let release = target::Release::load()?;
        let path = descriptor.ok_or_else(|| Blocker::new(code))?;
        let descriptor = Descriptor::load(path, "isolated-rehearsal", &release.platform_commit, code)?;
        if descriptor.distribution_sha256.as_deref() != Some(release.distribution_sha256.as_str())
            || source_identity == Some(&descriptor.identity())
        {
            return Err(Blocker::new(code));
        }
        let mut tx = snapshot(descriptor.options(code)?, code).await?;
        descriptor.verify(&mut tx, code).await?;
        verify_reader(&mut tx, code).await?;
        tx
    };
    let prepared: bool = sqlx::query_scalar(
        "SELECT to_regclass('public.tenant') IS NOT NULL \
         AND to_regclass('public._kn_migrations_core') IS NOT NULL \
         AND to_regprocedure('public.kn_pinned_tenant()') IS NOT NULL",
    )
    .fetch_one(&mut *tx)
    .await
    .map_err(|_| Blocker::new(code))?;
    if !prepared {
        return Err(Blocker::new(code));
    }
    target::Release::load()?.verify(&mut tx).await?;
    let exists: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM public.tenant WHERE slug = $1)")
        .bind(slug)
        .fetch_one(&mut *tx)
        .await
        .map_err(|_| Blocker::new(code))?;
    tx.rollback().await.map_err(|_| Blocker::new(code))?;
    if exists {
        return Err(Blocker::new("TARGET_TENANT_EXISTS"));
    }
    Ok(())
}

/// The synthetic configured target (kn-dev spec p7/03): a loopback database whose name marks it
/// as a migration fixture. No descriptor of a real target is accepted.
#[cfg(feature = "configured-target")]
pub(crate) fn configured_target() -> Result<kn_config::Database, Blocker> {
    let refused = || Blocker::new("TARGET_INVALID");
    let dsn = Secret::new(std::env::var("KN_MIGRATION_TARGET_DSN").map_err(|_| refused())?);
    let options = PgConnectOptions::from_str(dsn.expose()).map_err(|_| refused())?;
    if !matches!(options.get_host(), "127.0.0.1" | "::1" | "localhost")
        || options.get_socket().is_some()
        || !options
            .get_database()
            .is_some_and(|name| name.starts_with("kn_migration_target"))
    {
        return Err(refused());
    }
    kn_config::DatabaseBootstrap::from_vars([("DATABASE_URL", dsn.expose().as_str())])
        .map(|bootstrap| bootstrap.database)
        .map_err(|_| refused())
}

impl SourceConnection {
    pub(crate) fn identity(&self) -> Option<DatabaseIdentity> {
        self.identity.clone()
    }
}
