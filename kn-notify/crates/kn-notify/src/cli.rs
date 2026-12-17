//! Split binary commands. Serve never migrates; jobs accept the same declared module variables.
use crate::config::{Config, Topology, VARS};
use clap::{Parser, Subcommand};
use kn_config::{Bootstrap, DatabaseBootstrap, EXIT_CONFIG, NatsBootstrap};
use kn_core::config::FieldKeys;
use std::{process::ExitCode, sync::Arc};
/// `kn-notify [serve|migrate]`.
#[derive(Debug, Parser)]
#[command(name = "kn-notify", version)]
pub struct Cli {
    /// The command; serve when omitted.
    #[command(subcommand)]
    pub command: Option<Command>,
}
/// Split process operations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Subcommand)]
pub enum Command {
    /// Serve public/internal requests and deliver queued mail. Never creates schema/streams.
    Serve,
    /// Apply the private schema and provision its durable work stream, then exit.
    Migrate,
}
impl Cli {
    /// Resolved command, with serve as the default.
    pub fn command(&self) -> Command {
        self.command.unwrap_or(Command::Serve)
    }
}
/// Shared bootstrap and module parsing aggregate every error before binding a listener.
pub fn read_split() -> Result<(Bootstrap, Config, Arc<FieldKeys>), ExitCode> {
    let bootstrap = Bootstrap::from_env_with(&[VARS]);
    let vars = std::env::vars().collect();
    let config = Config::from_vars(
        &vars,
        Topology::Split,
        bootstrap.as_ref().map_or(8080, |b| b.server_port),
        None,
    );
    // The unsubscribe token's key ring (kn-dev spec p5/13 C7): core's field-key ring, with
    // `KELTA_ENCRYPTION_KEY_PREVIOUS` read as core reads it.
    let keys = bootstrap
        .as_ref()
        .ok()
        .map(|b| kn_core::config::field_keys_from_env(b.encryption_key.expose()).map(Arc::new));
    match (bootstrap, config, keys) {
        (Ok(b), Ok(c), Some(Ok(k))) => Ok((b, c, k)),
        (b, c, k) => {
            for errors in [b.err(), c.err(), k.and_then(Result::err)]
                .into_iter()
                .flatten()
            {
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
    // Kn-dev spec p4/07 C28: `seed-notify-module` builds core's registry, so the distribution set
    // is read first, as core's serve and migrate do; a database without the schema yet leaves
    // core's index. A missing database value is reported by the runner below.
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
/// The executable entry point, also used by packaging smoke checks.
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
            let (bootstrap, config, keys) = match read_split() {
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
                    keys.clone(),
                )?])
            })
        }
    }
}
#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use super::*;
    #[test]
    fn help_version_and_default_are_available_without_runtime_configuration() {
        assert_eq!(
            Cli::try_parse_from(["kn-notify"]).map(|c| c.command()).ok(),
            Some(Command::Serve)
        );
        assert_eq!(
            Cli::try_parse_from(["kn-notify", "migrate"])
                .map(|c| c.command())
                .ok(),
            Some(Command::Migrate)
        );
        for flag in ["--help", "--version"] {
            let e = Cli::try_parse_from(["kn-notify", flag]).expect_err("display request");
            assert_eq!(e.exit_code(), 0);
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod wiring_tests {
    use super::*;
    #[tokio::test]
    async fn split_and_all_in_one_share_module_without_serve_provisioning() {
        let signer = kn_service::assertion::testing::TestSigner::new();
        let vars = std::collections::BTreeMap::from([
            // `service` reads the distribution set first (kn-dev spec p4/07 C28): a reachable
            // database without core's schema answers at once, and the compiled index is kept.
            // An unreachable one waits for the pool's acquire timeout.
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
                "KN_ASSERTION_PUBLIC_KEYS".to_owned(),
                signer.public_key_pem(),
            ),
            ("KN_CORE_URL".to_owned(), "http://127.0.0.1:1".to_owned()),
            ("KN_NOTIFY_INTERNAL_PORT".to_owned(), "8081".to_owned()),
        ]);
        let bootstrap = Bootstrap::from_vars_with(vars.clone(), &[VARS]).unwrap();
        for topology in [Topology::Split, Topology::AllInOne] {
            let mut vars = vars.clone();
            if topology == Topology::AllInOne {
                vars.remove("KN_NOTIFY_INTERNAL_PORT");
            }
            let config = Config::from_vars(&vars, topology, bootstrap.server_port, None).unwrap();
            let service = crate::service(
                &bootstrap,
                &config,
                topology,
                crate::BUILD.name,
                crate::migrate::MIGRATE_COMMAND,
                Arc::new(FieldKeys::new([7; 32], Vec::new()).unwrap()),
            )
            .unwrap();
            assert_eq!(service.name(), crate::SERVICE_NAME);
            assert_eq!(
                service.before_ready_task_names(),
                ["notify settings events"]
            );
            assert_eq!(
                service.background_task_names(),
                [
                    "notify outbox relay",
                    "notify email delivery",
                    "notify push delivery",
                    "notify channel delivery"
                ]
            );
            assert_eq!(
                service.startup_task_names(),
                [
                    "notify schema, settings, outbox and stream checks",
                    kn_core::module_seed::SEED_TASK
                ]
            );
            let has_internal = service
                .routes()
                .table()
                .iter()
                .any(|route| route.path == crate::ports::PATH);
            assert_eq!(has_internal, topology == Topology::AllInOne);
            for name in service
                .startup_task_names()
                .into_iter()
                .chain(service.before_ready_task_names())
                .chain(service.background_task_names())
            {
                assert!(!name.contains("provision") && !name.contains("migrat"));
            }
        }
    }
}
