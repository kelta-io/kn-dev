//! Split binary commands. Serve never migrates; jobs accept the same declared module variables.
use crate::config::{Config, Topology, VARS};
use clap::{Parser, Subcommand};
use kn_config::{Bootstrap, DatabaseBootstrap, EXIT_CONFIG, NatsBootstrap};
use std::process::ExitCode;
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
pub fn read_split() -> Result<(Bootstrap, Config), ExitCode> {
    let bootstrap = Bootstrap::from_env_with(&[VARS]);
    let vars = std::env::vars().collect();
    let config = Config::from_vars(
        &vars,
        Topology::Split,
        bootstrap.as_ref().map_or(8080, |b| b.server_port),
        None,
    );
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
