//! The `kn-core` command line: `serve` (the default) and `migrate`.
//!
//! Subcommands replace profiles and toggles (spec p1/01, C19): `serve` never migrates, and
//! `migrate` is the one schema writer.

use std::process::ExitCode;

use clap::{Parser, Subcommand};

/// Kelta Next core service.
#[derive(Debug, Parser)]
#[command(name = "kn-core", version)]
pub struct Cli {
    /// What to run; `serve` when omitted.
    #[command(subcommand)]
    pub command: Option<Command>,
}

/// A `kn-core` subcommand.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Subcommand)]
pub enum Command {
    /// Serve HTTP until SIGTERM (the default).
    Serve,
    /// Apply the core's schema migrations, then exit.
    Migrate,
}

impl Cli {
    /// The subcommand to run.
    pub fn command(&self) -> Command {
        self.command.unwrap_or(Command::Serve)
    }
}

/// The binary's entry point: parse arguments (exit 2 on a usage error), read the bootstrap
/// config (exit 78), then run the subcommand.
pub fn main() -> ExitCode {
    let cli = match Cli::try_parse() {
        Ok(cli) => cli,
        Err(e) => {
            let code = e.exit_code();
            let _ = e.print();
            return ExitCode::from(u8::try_from(code).unwrap_or(2));
        }
    };
    let bootstrap = match kn_service::read_bootstrap() {
        Ok(bootstrap) => bootstrap,
        Err(code) => return code,
    };
    match cli.command() {
        Command::Serve => kn_service::serve(crate::BUILD, &bootstrap, |b| vec![crate::service(b)]),
        Command::Migrate => crate::migrate(&bootstrap),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use kn_config::Bootstrap;

    use super::*;

    fn bootstrap() -> Bootstrap {
        Bootstrap::from_vars([
            ("DATABASE_URL", "postgres://kelta@db/kelta"),
            ("NATS_URL", "nats://nats:4222"),
            ("KELTA_ENCRYPTION_KEY", "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8="),
        ])
        .unwrap()
    }

    #[test]
    fn serve_is_default_and_never_migrates() {
        assert_eq!(Cli::try_parse_from(["kn-core"]).unwrap().command(), Command::Serve);
        assert_eq!(
            Cli::try_parse_from(["kn-core", "serve"]).unwrap().command(),
            Command::Serve
        );
        assert_eq!(
            Cli::try_parse_from(["kn-core", "migrate"]).unwrap().command(),
            Command::Migrate
        );
        let service = crate::service(&bootstrap());
        let wired: Vec<&str> = service
            .startup_task_names()
            .into_iter()
            .chain(service.background_task_names())
            .collect();
        assert!(
            wired.iter().all(|name| !name.contains("migrat")),
            "serve wiring runs a migrator: {wired:?}"
        );
    }

    #[test]
    fn unknown_subcommand_is_a_usage_error() {
        let e = Cli::try_parse_from(["kn-core", "bogus"]).unwrap_err();
        assert_eq!(e.exit_code(), 2);
    }
}
