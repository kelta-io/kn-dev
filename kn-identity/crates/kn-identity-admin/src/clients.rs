//! `kn identity-client-secret <clientId> --out <path>` (spec p1/09a → Clients): sets a
//! confidential client's secret. It reads only the `DATABASE_*` values and
//! `KN_IDENTITY_HASH_KEY`.
//!
//! The secret is 32 CSPRNG bytes, base64url. Only its HMAC-SHA-256 under
//! `KN_IDENTITY_HASH_KEY` is stored, in a `PlatformTx` (findings 6 and 22). The secret goes only
//! to the new `0600` file `--out`: never to stdout, stderr or a log line. Without `--out` the
//! command is a usage error (exit `2`) and stores nothing. A client id that is not a confidential
//! client of the effective `identity.clients` exits `1`. A second run replaces the secret at once;
//! the old one stops working (finding 25).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::Args;
use kn_config::{ConfigErrors, Database, DatabaseBootstrap, Secret, ServiceVars, Telemetry};
use kn_db::migrate::check_schema;
use kn_db::{Db, DbOptions};
use kn_identity::clients::{Client, ClientType};
use kn_identity::config as identity_config;
use kn_identity::oidc::token::secret_hash;
use kn_identity::settings::IdentitySettings;
use kn_identity::store::sql;
use kn_identity::util::{b64url, random_bytes};
use kn_service::BuildInfo;

use crate::out_file::{OutFile, OutFileError};

/// The label of the secret write's `PlatformTx`.
pub const SECRET_TX: &str = "identity client secret";

/// The arguments of `kn identity-client-secret`.
#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct ClientSecretArgs {
    /// The confidential client's id in identity.clients.
    #[arg(value_name = "CLIENT_ID")]
    pub client_id: String,
    /// The new file the secret is written to (created with mode 0600; an existing path is
    /// refused). Required: the secret is never printed.
    #[arg(long, value_name = "PATH")]
    pub out: PathBuf,
}

/// The config of `kn identity-client-secret`.
#[derive(Clone)]
pub struct Config {
    /// Postgres.
    pub database: Database,
    /// Logs and OTLP export.
    pub telemetry: Telemetry,
    /// `KN_IDENTITY_HASH_KEY`.
    pub hash_key: Secret<Vec<u8>>,
}

impl std::fmt::Debug for Config {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Config").finish_non_exhaustive()
    }
}

impl Config {
    /// Reads and checks the given variables: every problem together, never a value.
    pub fn from_vars<I, K, V>(vars: I) -> Result<Self, ConfigErrors>
    where
        I: IntoIterator<Item = (K, V)>,
        K: Into<String>,
        V: Into<String>,
    {
        Self::from_vars_with(vars, &[identity_config::VARS])
    }

    /// Parses command input while accepting all bootstrap names of the calling binary.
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
        let hash_key = identity_config::hash_key_from(&ours)
            .map_err(|e| errors.extend(e.0))
            .ok();
        match (base, hash_key) {
            (Some(base), Some(hash_key)) if errors.is_empty() => Ok(Self {
                database: base.database,
                telemetry: base.telemetry,
                hash_key,
            }),
            _ => Err(ConfigErrors(errors)),
        }
    }

    /// Reads and checks the process environment.
    pub fn from_env() -> Result<Self, ConfigErrors> {
        Self::from_vars(identity_config::env_vars())
    }

    /// Reads command input with the caller's full declared environment.
    pub fn from_env_with(declared: &[ServiceVars]) -> Result<Self, ConfigErrors> {
        Self::from_vars_with(identity_config::env_vars(), declared)
    }
}

/// Why the secret was not set (each exits `1`).
#[derive(Debug, thiserror::Error)]
pub enum ClientSecretError {
    /// Not a confidential client of the effective `identity.clients`.
    #[error("{0} is not a confidential client of identity.clients")]
    NotConfidential(String),
    /// `--out` could not be created or written.
    #[error("--out: {0}")]
    Out(#[from] OutFileError),
    /// The schema is behind.
    #[error("{0}")]
    NotMigrated(String),
    /// The database or the settings failed.
    #[error("{0}")]
    Failed(String),
}

fn failed<E: std::fmt::Display>(context: &str) -> impl Fn(E) -> ClientSecretError + '_ {
    move |e| ClientSecretError::Failed(format!("{context}: {e}"))
}

/// `kn identity-client-secret`: reads the environment, runs, answers the exit code (`0`, `1`,
/// or `78` for the config).
pub fn main(args: &ClientSecretArgs, build: BuildInfo, migrate_command: &'static str) -> ExitCode {
    main_with(args, build, migrate_command, &[identity_config::VARS])
}

/// Runs the command with the declarations of its containing binary (p2/13).
pub fn main_with(
    args: &ClientSecretArgs,
    build: BuildInfo,
    migrate_command: &'static str,
    declared: &[ServiceVars],
) -> ExitCode {
    let config = match Config::from_env_with(declared) {
        Ok(config) => config,
        Err(errors) => return crate::config_failure(&errors),
    };
    crate::job(
        &config.telemetry,
        build,
        "identity-client-secret",
        run(&config, args, migrate_command),
        |()| {},
    )
}

/// Sets the secret of `args.client_id`, checked against the effective `identity.clients`
/// (core's settings tables, kn-identity's compiled default).
pub async fn run(
    config: &Config,
    args: &ClientSecretArgs,
    migrate_command: &'static str,
) -> Result<(), ClientSecretError> {
    let (db, settings, _tenants) =
        kn_core::settings::connect(&config.database, DbOptions::default()).map_err(failed("database"))?;
    let result = async {
        check_schema(&db, &kn_identity::migrate::migrations(), migrate_command)
            .await
            .map_err(|e| ClientSecretError::NotMigrated(e.to_string()))?;
        settings.load().await.map_err(failed("settings"))?;
        let clients = IdentitySettings::new(settings.clone()).platform().clients();
        set_secret(&db, &clients, &config.hash_key, &args.client_id, &args.out).await
    }
    .await;
    db.close().await;
    result
}

/// Sets the secret of `client_id`, one of `clients`, and writes it to the new file `out`.
pub async fn set_secret(
    db: &Db,
    clients: &[Client],
    hash_key: &Secret<Vec<u8>>,
    client_id: &str,
    out: &Path,
) -> Result<(), ClientSecretError> {
    if !clients
        .iter()
        .any(|c| c.client_id == client_id && c.client_type == ClientType::Confidential)
    {
        return Err(ClientSecretError::NotConfidential(client_id.to_owned()));
    }
    let mut file = OutFile::create(out)?;
    let secret = Secret::new(b64url(&random_bytes::<32>()));
    let hash = secret_hash(hash_key, secret.expose());
    let mut tx = db.begin_platform(SECRET_TX).await.map_err(failed("database"))?;
    sql::set_client_secret_hash(&mut tx, client_id, &hash)
        .await
        .map_err(failed("client secret"))?;
    file.write(&secret)?;
    tx.commit().await.map_err(failed("commit"))?;
    file.keep();
    tracing::info!(
        target: "security",
        action = "clients.secret_set",
        actor = "identity-client-secret",
        client_id,
        "client secret"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use clap::Parser;
    use kn_identity::util::{b64url_decode, hmac_sha256};
    use serde_json::json;
    use sqlx::postgres::{PgConnectOptions, PgPoolOptions};

    use super::*;
    use crate::testing::{migrated, scratch_dir};

    #[derive(Debug, Parser)]
    struct Cli {
        #[command(flatten)]
        args: ClientSecretArgs,
    }

    const KEY: [u8; 32] = [9; 32];

    fn confidential() -> Vec<Client> {
        kn_identity::clients::usable(&json!([{
            "clientId": "conformance",
            "name": "Conformance",
            "type": "confidential",
            "tokenEndpointAuthMethods": ["client_secret_basic"],
            "redirectRule": "exact",
            "redirectUris": ["https://app.example.test/callback"],
            "postLogoutRedirectUris": ["https://app.example.test/"],
            "scopes": ["openid"],
            "accessTokenTtlSeconds": 300,
            "idTokenTtlSeconds": 300
        }]))
    }

    async fn stored(db: &Db, client_id: &str) -> Option<[u8; 32]> {
        let mut tx = db.begin_platform("test").await.unwrap();
        let hash = sql::client_secret_hash(&mut tx, client_id).await.unwrap();
        tx.commit().await.unwrap();
        hash.map(|h| *h.expose())
    }

    fn written(path: &Path) -> String {
        std::fs::read_to_string(path).unwrap().trim_end().to_owned()
    }

    #[test]
    fn without_out_is_a_usage_error() {
        let e = Cli::try_parse_from(["kn", "conformance"]).unwrap_err();
        assert_eq!(e.exit_code(), 2);
        let ok = Cli::try_parse_from(["kn", "conformance", "--out", "/tmp/x"]).unwrap();
        assert_eq!(ok.args.client_id, "conformance");
    }

    #[test]
    fn config_names_each_missing_variable_and_never_a_value() {
        let errors = Config::from_vars([("KN_IDENTITY_HASH_KEY", "short-secret-value")]).unwrap_err();
        let text = errors.to_string();
        assert!(text.contains("DATABASE_URL"), "{text}");
        assert!(text.contains("KN_IDENTITY_HASH_KEY"), "{text}");
        assert!(!text.contains("short-secret-value"), "{text}");
    }

    /// C16 and finding 6: the secret is written only to its `--out` file, `0600`, and stored
    /// only as the HMAC under `KN_IDENTITY_HASH_KEY`.
    #[sqlx::test(migrations = false)]
    async fn secret_is_written_only_to_out_and_stored_only_as_an_hmac(pool: PgPoolOptions, connect: PgConnectOptions) {
        let tdb = migrated(pool, connect).await;
        let db = tdb.db();
        let dir = scratch_dir();
        let out = dir.join("secret");
        set_secret(&db, &confidential(), &Secret::new(KEY.to_vec()), "conformance", &out)
            .await
            .unwrap();
        let secret = written(&out);
        assert_eq!(b64url_decode(&secret).unwrap().len(), 32);
        use std::os::unix::fs::PermissionsExt as _;
        assert_eq!(std::fs::metadata(&out).unwrap().permissions().mode() & 0o777, 0o600);
        let hash = stored(&db, "conformance").await.unwrap();
        assert_eq!(hash, hmac_sha256(&KEY, secret.as_bytes()));
        assert_ne!(&hash[..], secret.as_bytes());
    }

    /// Finding 25: a second run replaces the secret at once.
    #[sqlx::test(migrations = false)]
    async fn a_second_run_replaces_the_secret(pool: PgPoolOptions, connect: PgConnectOptions) {
        let tdb = migrated(pool, connect).await;
        let db = tdb.db();
        let dir = scratch_dir();
        let key = Secret::new(KEY.to_vec());
        set_secret(&db, &confidential(), &key, "conformance", &dir.join("one"))
            .await
            .unwrap();
        set_secret(&db, &confidential(), &key, "conformance", &dir.join("two"))
            .await
            .unwrap();
        let (one, two) = (written(&dir.join("one")), written(&dir.join("two")));
        assert_ne!(one, two);
        let hash = stored(&db, "conformance").await.unwrap();
        assert_eq!(hash, hmac_sha256(&KEY, two.as_bytes()));
        assert_ne!(hash, hmac_sha256(&KEY, one.as_bytes()));
    }

    #[sqlx::test(migrations = false)]
    async fn existing_out_or_a_public_client_stores_nothing(pool: PgPoolOptions, connect: PgConnectOptions) {
        let tdb = migrated(pool, connect).await;
        let db = tdb.db();
        let dir = scratch_dir();
        let key = Secret::new(KEY.to_vec());
        let taken = dir.join("taken");
        std::fs::write(&taken, "keep me").unwrap();
        let e = set_secret(&db, &confidential(), &key, "conformance", &taken)
            .await
            .unwrap_err();
        assert!(matches!(e, ClientSecretError::Out(OutFileError::Exists(_))), "{e}");
        assert_eq!(std::fs::read_to_string(&taken).unwrap(), "keep me");
        // The seeded clients are public.
        let seeded = IdentitySettings::new(kn_core::settings::over(
            &db,
            &core_tenancy::TenantRegistry::new(db.clone()),
        ));
        seeded.settings().load().await.unwrap();
        let clients = seeded.platform().clients();
        assert!(!clients.is_empty());
        for client in &clients {
            let e = set_secret(&db, &clients, &key, &client.client_id, &dir.join("public"))
                .await
                .unwrap_err();
            assert!(matches!(e, ClientSecretError::NotConfidential(_)), "{e}");
        }
        let e = set_secret(&db, &confidential(), &key, "unknown", &dir.join("unknown"))
            .await
            .unwrap_err();
        assert!(matches!(e, ClientSecretError::NotConfidential(_)), "{e}");
        assert!(!dir.join("public").exists() && !dir.join("unknown").exists());
        assert!(stored(&db, "conformance").await.is_none());
    }
}
