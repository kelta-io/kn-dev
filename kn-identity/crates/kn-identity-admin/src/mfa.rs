//! `kn identity-mfa-rewrap` and `kn identity-mfa-reset` (kn-dev spec p5/05 C5, C11 →
//! Break-glass): the operator runners of the second factor. Their work is kn-identity's
//! (`kn_identity::mfa::ops`, tested there); this module reads the config, builds what the work
//! needs, prints the counts and answers the exit code. Neither prints a seed, a code or a key.
//!
//! - `mfa-rewrap` reads `DATABASE_*`, `KELTA_ENCRYPTION_KEY` and `KELTA_ENCRYPTION_KEY_PREVIOUS`
//!   only. It rewraps every seed a previous key sealed, every tenant one `TenantTx` each, and
//!   prints `rewrapped`, `current` and `unreadable`. Exit `0`, `1` when any seed is unreadable or
//!   the run failed, `78` on bad config.
//! - `mfa-reset --tenant <slug> --user <id>` reads the serve environment (it purges the user's
//!   sessions in KV, stages the notice and the audit entry, and reads core's view of the user, so
//!   `KN_CORE_URL` must reach the running core). Exit `0`, `1` no such factor or a failure, `2`
//!   usage, `78` config.

use std::collections::BTreeMap;
use std::process::ExitCode;

use clap::Args;
use kn_config::{Bootstrap, ConfigErrors, Database, DatabaseBootstrap, Secret, ServiceVars, Telemetry};
use kn_db::DbOptions;
use kn_db::migrate::check_schema;
use kn_identity::config::{self as identity_config, IdentityConfig, Topology};
use kn_identity::mfa::ops::{self, OperatorResetError, RewrapCounts};
use kn_identity::mfa::seal::SeedKeys;
use kn_service::BuildInfo;
use uuid::Uuid;

/// The arguments of `kn identity-mfa-rewrap` (none).
#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct MfaRewrapArgs {}

/// The arguments of `kn identity-mfa-reset`.
#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct MfaResetArgs {
    /// The tenant's slug.
    #[arg(long, value_name = "SLUG")]
    pub tenant: String,
    /// The user's id.
    #[arg(long, value_name = "USER_ID")]
    pub user: Uuid,
}

/// The config of `kn identity-mfa-rewrap`.
#[derive(Clone)]
pub struct RewrapConfig {
    /// Postgres.
    pub database: Database,
    /// Logs and OTLP export.
    pub telemetry: Telemetry,
    /// `KELTA_ENCRYPTION_KEY`.
    pub current: Secret<[u8; 32]>,
    /// `KELTA_ENCRYPTION_KEY_PREVIOUS`.
    pub previous: Vec<Secret<[u8; 32]>>,
}

impl std::fmt::Debug for RewrapConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RewrapConfig").finish_non_exhaustive()
    }
}

impl RewrapConfig {
    /// Reads and checks the given variables: every problem together, never a value.
    pub fn from_vars_with<I, K, V>(vars: I, declared: &[ServiceVars]) -> Result<Self, ConfigErrors>
    where
        I: IntoIterator<Item = (K, V)>,
        K: Into<String>,
        V: Into<String>,
    {
        let ours: BTreeMap<String, String> = vars.into_iter().map(|(k, v)| (k.into(), v.into())).collect();
        let mut errors = Vec::new();
        let base = DatabaseBootstrap::from_vars_with(ours.clone(), declared)
            .map_err(|e| errors.extend(e.0))
            .ok();
        let current = identity_config::encryption_key_from(&ours)
            .map_err(|e| errors.extend(e.0))
            .ok();
        let previous = identity_config::previous_keys_from(&ours)
            .map_err(|e| errors.extend(e.0))
            .ok();
        match (base, current, previous) {
            (Some(base), Some(current), Some(previous)) if errors.is_empty() => Ok(Self {
                database: base.database,
                telemetry: base.telemetry,
                current,
                previous,
            }),
            _ => Err(ConfigErrors(errors)),
        }
    }
}

/// Why a rewrap did not finish.
#[derive(Debug, thiserror::Error)]
pub enum RewrapError {
    /// The schema is behind.
    #[error("{0}")]
    NotMigrated(String),
    /// The database, the tenant registry or the key ring failed.
    #[error("{0}")]
    Failed(String),
}

/// The exit code of a finished rewrap: `1` while any seed is unreadable (the previous key must
/// not be retired yet), else `0`.
pub fn rewrap_exit(counts: &RewrapCounts) -> ExitCode {
    if counts.unreadable > 0 {
        ExitCode::from(crate::EXIT_FAILED)
    } else {
        ExitCode::SUCCESS
    }
}

/// `kn identity-mfa-rewrap` with the declarations of its containing binary.
pub fn rewrap_main_with(
    _args: &MfaRewrapArgs,
    build: BuildInfo,
    migrate_command: &'static str,
    declared: &[ServiceVars],
) -> ExitCode {
    let config = match RewrapConfig::from_vars_with(identity_config::env_vars(), declared) {
        Ok(config) => config,
        Err(errors) => return crate::config_failure(&errors),
    };
    let mut finished = None;
    let code = crate::job(
        &config.telemetry,
        build,
        "identity-mfa-rewrap",
        rewrap(&config, migrate_command),
        |counts: &RewrapCounts| {
            print_line(&format!(
                "rewrapped={} current={} unreadable={}",
                counts.rewrapped, counts.current, counts.unreadable
            ));
            finished = Some(*counts);
        },
    );
    match finished {
        Some(counts) => rewrap_exit(&counts),
        None => code,
    }
}

fn fail(context: &str, e: &dyn std::fmt::Display) -> RewrapError {
    RewrapError::Failed(format!("{context}: {e}"))
}

/// Rewraps every tenant's seeds (C5).
///
/// # Errors
///
/// [`RewrapError`].
pub async fn rewrap(config: &RewrapConfig, migrate_command: &'static str) -> Result<RewrapCounts, RewrapError> {
    let keys = SeedKeys::new(&config.current, &config.previous).map_err(|e| fail("key ring", &e))?;
    let (db, _settings, tenants) =
        kn_core::settings::connect(&config.database, DbOptions::default()).map_err(|e| fail("database", &e))?;
    let result = async {
        check_schema(&db, &kn_identity::migrate::migrations(), migrate_command)
            .await
            .map_err(|e| RewrapError::NotMigrated(e.to_string()))?;
        tenants.load().await.map_err(|e| fail("tenants", &e))?;
        rewrap_all(&db, &keys, tenants.snapshot().iter().map(|t| t.id)).await
    }
    .await;
    db.close().await;
    result
}

/// Rewraps the seeds of `tenants`, one after the other, and adds the counts.
///
/// # Errors
///
/// The database.
pub async fn rewrap_all(
    db: &kn_db::Db,
    keys: &SeedKeys,
    tenants: impl Iterator<Item = kn_db::TenantId>,
) -> Result<RewrapCounts, RewrapError> {
    let mut counts = RewrapCounts::default();
    for tenant in tenants {
        let found = ops::rewrap_tenant(db, keys, tenant)
            .await
            .map_err(|e| RewrapError::Failed(format!("tenant {}: {e}", tenant.as_uuid())))?;
        counts.add(found);
    }
    Ok(counts)
}

/// Why an operator reset did not run.
#[derive(Debug, thiserror::Error)]
pub enum ResetError {
    /// No tenant has the slug.
    #[error("no tenant {0}")]
    UnknownTenant(String),
    /// The user has no factor.
    #[error("{0}")]
    Reset(#[from] OperatorResetError),
    /// A connection, the settings or the registry failed.
    #[error("{0}")]
    Failed(String),
}

/// `kn identity-mfa-reset` with the declarations of its containing binary.
pub fn reset_main_with(
    args: &MfaResetArgs,
    build: BuildInfo,
    binary: &'static str,
    declared: &[ServiceVars],
) -> ExitCode {
    let bootstrap = match Bootstrap::from_vars_with(identity_config::env_vars(), declared) {
        Ok(bootstrap) => bootstrap,
        Err(errors) => return crate::config_failure(&errors),
    };
    let vars: BTreeMap<String, String> = identity_config::env_vars().into_iter().collect();
    let identity = match IdentityConfig::from_vars(&vars, Topology::Split, bootstrap.server_port, None) {
        Ok(identity) => identity,
        Err(errors) => return crate::config_failure(&errors),
    };
    crate::job(
        &bootstrap.telemetry,
        build,
        "identity-mfa-reset",
        reset(&bootstrap, &identity, binary, args),
        |sessions: &u32| print_line(&format!("reset=1 sessions_ended={sessions}")),
    )
}

/// Writes the runner's one result line to stdout: counts only, never a seed or a code.
fn print_line(line: &str) {
    use std::io::Write as _;
    let _ = writeln!(std::io::stdout().lock(), "{line}");
}

/// The break-glass reset (C11): the user's factor removed with actor `operator`.
///
/// # Errors
///
/// [`ResetError`].
pub async fn reset(
    bootstrap: &Bootstrap,
    identity: &IdentityConfig,
    binary: &'static str,
    args: &MfaResetArgs,
) -> Result<u32, ResetError> {
    let (state, db, nats) = kn_identity::operator_state(bootstrap, identity, binary)
        .await
        .map_err(|e| ResetError::Failed(e.to_string()))?;
    let result = async {
        let tenant = state
            .tenants
            .by_slug(&args.tenant)
            .ok_or_else(|| ResetError::UnknownTenant(args.tenant.clone()))?;
        Ok(ops::operator_reset(&state, tenant.id, args.user).await?)
    }
    .await;
    let _ = nats.drain(std::time::Duration::from_secs(5)).await;
    db.close().await;
    result
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use clap::Parser;
    use sqlx::postgres::{PgConnectOptions, PgPoolOptions};

    use super::*;
    use crate::testing::migrated;

    #[derive(Debug, Parser)]
    struct ResetCli {
        #[command(flatten)]
        args: MfaResetArgs,
    }

    /// C11 → Break-glass: `--tenant` and a UUID `--user` are required (exit `2`).
    #[test]
    fn mfa_reset_needs_a_tenant_and_a_user_id() {
        assert!(ResetCli::try_parse_from(["kn", "--user", &Uuid::nil().to_string()]).is_err());
        assert!(ResetCli::try_parse_from(["kn", "--tenant", "acme", "--user", "not-a-uuid"]).is_err());
        let parsed = ResetCli::try_parse_from(["kn", "--tenant", "acme", "--user", &Uuid::nil().to_string()]).unwrap();
        assert_eq!(parsed.args.tenant, "acme");
    }

    /// C5: the config names a bad key, never its value; a missing current key is required.
    #[test]
    fn mfa_rewrap_config_names_the_variable() {
        let declared = [identity_config::VARS];
        let base = [
            ("DATABASE_HOST", "localhost"),
            ("DATABASE_NAME", "kelta"),
            ("DATABASE_USER", "kn"),
            ("DATABASE_PASSWORD", "secret-password-value"),
        ];
        let error = RewrapConfig::from_vars_with(base, &declared).unwrap_err().to_string();
        assert!(error.contains("KELTA_ENCRYPTION_KEY"), "{error}");
        let mut bad: Vec<(&str, &str)> = base.to_vec();
        bad.push(("KELTA_ENCRYPTION_KEY", "AAAA"));
        bad.push(("KELTA_ENCRYPTION_KEY_PREVIOUS", "not-base64-value"));
        let error = RewrapConfig::from_vars_with(bad, &declared).unwrap_err().to_string();
        assert!(error.contains("KELTA_ENCRYPTION_KEY_PREVIOUS"), "{error}");
        assert!(
            !error.contains("not-base64-value") && !error.contains("AAAA"),
            "{error}"
        );
    }

    /// C5: a rewrap of tenants without factors counts nothing and exits `0`; any unreadable seed
    /// exits `1`, so the previous key is not retired.
    #[sqlx::test(migrations = false)]
    async fn mfa_rewrap_counts_and_exit_codes(pool: PgPoolOptions, connect: PgConnectOptions) {
        let tdb = migrated(pool, connect).await;
        let db = tdb.db();
        let tenant = Uuid::now_v7();
        let mut admin = tdb.admin().await;
        sqlx::query(
            "INSERT INTO tenant (id, slug, name, edition, status, updated_at) \
             VALUES ($1, 'acme', 'Acme', 'PROFESSIONAL', 'ACTIVE', now())",
        )
        .bind(tenant)
        .execute(&mut admin)
        .await
        .unwrap();
        let keys = SeedKeys::new(&Secret::new([9; 32]), &[Secret::new([8; 32])]).unwrap();
        let counts = rewrap_all(&db, &keys, [kn_db::TenantId::from_uuid(tenant).unwrap()].into_iter())
            .await
            .unwrap();
        assert_eq!(counts, RewrapCounts::default());
        assert_eq!(rewrap_exit(&counts), ExitCode::SUCCESS);
        let unreadable = RewrapCounts {
            unreadable: 1,
            ..RewrapCounts::default()
        };
        assert_eq!(rewrap_exit(&unreadable), ExitCode::from(crate::EXIT_FAILED));
    }
}
