//! Split binary commands: `serve` (the default) and `migrate`.
use crate::config::{Config, Topology, VARS};
use clap::{Parser, Subcommand};
use kn_config::{Bootstrap, DatabaseBootstrap, EXIT_CONFIG, NatsBootstrap};
use std::process::ExitCode;

/// `kn-files [serve|migrate]`.
#[derive(Debug, Parser)]
#[command(name = "kn-files", version)]
pub struct Cli {
    /// The command; serve when omitted.
    #[command(subcommand)]
    pub command: Option<Command>,
}

/// Split process operations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Subcommand)]
pub enum Command {
    /// Serve the module's routes. Never registers anything.
    Serve,
    /// Register this build's module version, then exit.
    Migrate,
}

impl Cli {
    /// The command, serve by default.
    pub fn command(&self) -> Command {
        self.command.unwrap_or(Command::Serve)
    }
}

/// Bootstrap and module values, every problem reported before a listener binds (exit 78).
///
/// # Errors
/// The exit code after printing each problem.
pub fn read_split() -> Result<(Bootstrap, Config), ExitCode> {
    let bootstrap = Bootstrap::from_env_with(&[VARS]);
    let vars = std::env::vars().collect();
    let config = Config::from_vars(&vars, Topology::Split, None);
    match (bootstrap, config) {
        (Ok(b), Ok(c)) => Ok((b, c)),
        (b, c) => {
            for errors in [b.err(), c.err()].into_iter().flatten() {
                for line in errors.to_string().lines() {
                    eprintln!("config error: {line}");
                }
            }
            Err(ExitCode::from(EXIT_CONFIG))
        }
    }
}

fn migrate() -> ExitCode {
    let nats = match NatsBootstrap::from_env() {
        Ok(b) => b.nats,
        Err(errors) => {
            if let Err(database) = DatabaseBootstrap::from_env_with(&[VARS]) {
                for line in database.to_string().lines() {
                    eprintln!("config error: {line}");
                }
            }
            for line in errors.to_string().lines() {
                eprintln!("config error: {line}");
            }
            return ExitCode::from(EXIT_CONFIG);
        }
    };
    if let Ok(database) = DatabaseBootstrap::from_env_with(&[VARS])
        && let Err(error) = kn_core::module_seed::load_distribution(&database.database)
    {
        eprintln!("error: the distribution modules: {error}");
        return ExitCode::FAILURE;
    }
    kn_db::migrate::main_with_declared(
        crate::BUILD.name,
        crate::BUILD.version,
        vec![crate::migrate::migrations()],
        crate::migrate::steps(nats, crate::BUILD.name),
        Box::new(|_| Box::pin(async { kn_db::DbOptions::default() })),
        &[VARS],
    )
}

/// The executable entry point.
pub fn main() -> ExitCode {
    let cli = match Cli::try_parse() {
        Ok(c) => c,
        Err(e) => {
            let code = e.exit_code();
            let _ = e.print();
            return ExitCode::from(u8::try_from(code).unwrap_or(2));
        }
    };
    match cli.command() {
        Command::Migrate => migrate(),
        Command::Serve => {
            let (bootstrap, config) = match read_split() {
                Ok(c) => c,
                Err(code) => return code,
            };
            kn_service::serve(crate::BUILD, &bootstrap, |b| {
                Ok(vec![crate::service(
                    b,
                    &config,
                    Topology::Split,
                    crate::BUILD.name,
                    crate::migrate::MIGRATE_COMMAND,
                )?])
            })
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn help_version_and_default_need_no_configuration() {
        assert_eq!(
            Cli::try_parse_from(["kn-files"]).map(|c| c.command()).ok(),
            Some(Command::Serve)
        );
        assert_eq!(
            Cli::try_parse_from(["kn-files", "migrate"])
                .map(|c| c.command())
                .ok(),
            Some(Command::Migrate)
        );
        for flag in ["--help", "--version"] {
            assert_eq!(
                Cli::try_parse_from(["kn-files", flag])
                    .expect_err("display")
                    .exit_code(),
                0
            );
        }
    }

    /// C1: one `service()` for both topologies, with the module routes on its listener.
    #[tokio::test]
    async fn split_and_all_in_one_share_the_service() {
        let vars = std::collections::BTreeMap::from([
            (
                "DATABASE_URL".to_owned(),
                std::env::var("DATABASE_URL")
                    .unwrap_or_else(|_| "postgres://kelta@127.0.0.1:1/kelta".to_owned()),
            ),
            ("NATS_URL".to_owned(), "nats://127.0.0.1:1".to_owned()),
            (
                "KELTA_ENCRYPTION_KEY".to_owned(),
                "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8=".to_owned(),
            ),
            (
                "KN_INTERNAL_TOKEN".to_owned(),
                "internal-token-0123456789abcdefghij".to_owned(),
            ),
            (
                "KN_CORE_INTERNAL_URL".to_owned(),
                "http://127.0.0.1:1".to_owned(),
            ),
            (
                "KN_ASSERTION_PUBLIC_KEYS".to_owned(),
                kn_service::assertion::testing::TestSigner::new().public_key_pem(),
            ),
        ]);
        let bootstrap = Bootstrap::from_vars_with(vars.clone(), &[VARS]).unwrap();
        for topology in [Topology::Split, Topology::AllInOne] {
            let config = Config::from_vars(&vars, topology, None).unwrap();
            let service = crate::service(
                &bootstrap,
                &config,
                topology,
                crate::BUILD.name,
                crate::migrate::MIGRATE_COMMAND,
            )
            .unwrap();
            assert_eq!(service.name(), crate::SERVICE_NAME);
            assert_eq!(
                service.before_ready_task_names(),
                [crate::wiring::CONFIG_TASK]
            );
            assert_eq!(
                service.startup_task_names(),
                [
                    kn_core::module_seed::SEED_TASK,
                    crate::wiring::SCHEMA_CHECK,
                    crate::wiring::AUDIT_PARTITIONS,
                    crate::wiring::MODULE_TASK
                ]
            );
            let paths: Vec<&str> = service
                .routes()
                .table()
                .iter()
                .map(|route| route.path)
                .collect();
            for path in crate::wiring::ROUTE_PATHS
                .into_iter()
                .chain([crate::wiring::HEALTH_PATH])
            {
                assert!(paths.contains(&path), "{path}: {paths:?}");
            }
        }
    }
}
