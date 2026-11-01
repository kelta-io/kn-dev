//! The `kn` command line: `serve` (the default) and `migrate`, as in every split binary.

use std::process::ExitCode;

use clap::{Parser, Subcommand};

/// Kelta Next, every service in one process.
#[derive(Debug, Parser)]
#[command(name = "kn", version)]
pub struct Cli {
    /// What to run; `serve` when omitted.
    #[command(subcommand)]
    pub command: Option<Command>,
}

/// A `kn` subcommand.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Subcommand)]
pub enum Command {
    /// Serve every service on SERVER_PORT until SIGTERM (the default).
    Serve,
    /// Apply every service's schema migrations and post-migrate steps, then exit.
    Migrate,
}

impl Cli {
    /// The subcommand to run.
    pub fn command(&self) -> Command {
        self.command.unwrap_or(Command::Serve)
    }
}

/// The binary's entry point: parse arguments (exit 2 on a usage error), then run the
/// subcommand. Each reads its own config (exit 78): `serve` the whole bootstrap, `migrate` only
/// the `DATABASE_*` and `NATS_*` values (spec p1/02, C15; spec p1/05).
pub fn main() -> ExitCode {
    let cli = match Cli::try_parse() {
        Ok(cli) => cli,
        Err(e) => {
            let code = e.exit_code();
            let _ = e.print();
            return ExitCode::from(u8::try_from(code).unwrap_or(2));
        }
    };
    match cli.command() {
        Command::Serve => {
            let bootstrap = match kn_service::read_bootstrap() {
                Ok(bootstrap) => bootstrap,
                Err(code) => return code,
            };
            kn_service::serve(crate::BUILD, &bootstrap, crate::services)
        }
        Command::Migrate => crate::migrate(),
    }
}
