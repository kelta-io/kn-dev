//! The `kn` command line: `serve` (the default) and `migrate`, as in every split binary, the
//! core's operator commands `outbox dead` and `streams sync`, and kn-identity's one-shot commands
//! `bootstrap` and `identity-client-secret` ([`crate::identity_commands`]).
//!
//! The operator commands are kn-core's own clap types and runners (`kn_core::cli`), embedded
//! here, not copies: `kn outbox dead …` and `kn streams sync` take the same arguments, read the
//! same config and exit with the same codes as `kn-core`'s, and connect as `kn`.

use std::process::ExitCode;

use clap::{Parser, Subcommand};
use kn_core::cli::{EventsCommand, OutboxCommand, RateAdmissionCommand, StreamsCommand};
use kn_core::module_signing::cli::ModulesCommand;
use kn_core::node_usage::OrgTreeCommand;
use kn_core::protection::ProtectionCommand;

use crate::config_export::ConfigCommand;
use crate::identity_commands::IdentityCommand;

/// Kelta Next, every service in one process.
#[derive(Debug, Parser)]
#[command(name = "kn", version)]
pub struct Cli {
    /// What to run; `serve` when omitted.
    #[command(subcommand)]
    pub command: Option<Command>,
}

/// A `kn` subcommand.
#[derive(Debug, Clone, PartialEq, Eq, Subcommand)]
pub enum Command {
    /// Serve every service until SIGTERM, the edge on SERVER_PORT (the default).
    Serve,
    /// Apply every service's schema migrations and post-migrate steps, then exit.
    Migrate,
    /// Inspect the work consumers' dead letters.
    Events {
        /// What to do.
        #[command(subcommand)]
        command: EventsCommand,
    },
    /// Inspect the transactional outbox.
    Outbox {
        /// What to do.
        #[command(subcommand)]
        command: OutboxCommand,
    },
    /// Manage the NATS streams.
    Streams {
        /// What to do.
        #[command(subcommand)]
        command: StreamsCommand,
    },
    /// The rate admission authority (spec p2/18): needs only the database values.
    RateAdmission {
        /// What to do.
        #[command(subcommand)]
        command: RateAdmissionCommand,
    },
    /// Erasure (spec p10/08 R40): `erasure reapply`.
    Erasure {
        /// What to do.
        #[command(subcommand)]
        command: kn_core::erasure_cli::ErasureCommand,
    },
    /// kn-core's field protection commands (spec p2/21).
    Protection {
        /// What to do.
        #[command(subcommand)]
        command: ProtectionCommand,
    },
    /// kn-core's module signing keys (spec p4/02 C3): `modules keys rotate`.
    Modules {
        /// What to do.
        #[command(subcommand)]
        command: ModulesCommand,
    },
    /// kn-core's org tree counters (kn-dev spec p9/11 R10): `org-tree recount-usage`.
    OrgTree {
        /// What to do.
        #[command(subcommand)]
        command: OrgTreeCommand,
    },
    /// The audit chain (kn-dev spec p10/19 R37, R42): `audit verify <export>`, `audit redact`.
    Audit {
        /// What to do.
        #[command(subcommand)]
        command: kn_core::audit_chain::cli::AuditCommand,
    },
    /// kn-identity's `bootstrap` and `identity-client-secret`.
    #[command(flatten)]
    Identity(IdentityCommand),
    /// The tenant's configuration through the public API (spec p2/20): needs no service value.
    Config {
        /// The subcommand.
        #[command(subcommand)]
        command: ConfigCommand,
    },
}

impl Cli {
    /// The subcommand to run.
    pub fn command(&self) -> Command {
        self.command.clone().unwrap_or(Command::Serve)
    }
}

/// The binary's entry point: parse arguments (exit 2 on a usage error), then run the
/// subcommand. Each reads its own config (exit 78): `serve` the whole bootstrap, kn-identity's
/// and kn-edge's values ([`crate::read_config`]), `migrate` only the `DATABASE_*` and `NATS_*`
/// values and the issuer base (spec p1/02, C15; spec p1/05), `outbox dead` only the `DATABASE_*`
/// values, `streams sync` the
/// `NATS_*` and `DATABASE_*` values (it reads the stream settings, spec p1/04), and the identity
/// commands theirs (spec p1/09a).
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
        Command::Serve => match crate::read_config() {
            Ok(config) => crate::serve::serve(&config),
            Err(code) => code,
        },
        Command::Migrate => crate::migrate(),
        // kn-identity's and kn-edge's declared `KN_*` names are accepted (`DECLARED_VARS`), so the
        // operator commands run in the `kn` container too; `outbox dead` also covers kn-identity's
        // outbox in schema `identity` (spec p1/09b X3).
        Command::Outbox { command } => kn_core::cli::outbox_with(
            command,
            crate::DECLARED_VARS,
            &[
                kn_identity::store::outbox_schema(),
                kn_identity::store::audit_queue_schema(),
                kn_notify::store::outbox_schema(),
            ],
        ),
        Command::Events { command } => kn_core::cli::events_with(crate::BUILD.name, command, crate::DECLARED_VARS),
        Command::Streams { command } => kn_core::cli::streams_with(crate::BUILD.name, command, crate::DECLARED_VARS),
        Command::RateAdmission { command } => kn_core::cli::rate_admission_with(command, crate::DECLARED_VARS),
        Command::Erasure { command } => kn_core::cli::erasure_with(command, crate::DECLARED_VARS),
        Command::Protection { command } => kn_core::protection::protection_with(command, crate::DECLARED_VARS),
        Command::Modules { command } => kn_core::module_signing::cli::modules_with(command, crate::DECLARED_VARS),
        Command::OrgTree { command } => kn_core::cli::org_tree_with(command, crate::DECLARED_VARS),
        Command::Audit { command } => kn_core::cli::audit_with(command, crate::DECLARED_VARS),
        Command::Identity(command) => command.run(),
        Command::Config { command } => command.run(),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use kn_core::cli::DeadCommand;

    use super::*;

    fn parse(args: &[&str]) -> Command {
        Cli::try_parse_from(args).unwrap().command()
    }

    #[test]
    fn serve_is_the_default() {
        assert_eq!(parse(&["kn"]), Command::Serve);
        assert_eq!(parse(&["kn", "serve"]), Command::Serve);
        assert_eq!(parse(&["kn", "migrate"]), Command::Migrate);
    }

    #[test]
    fn org_tree_recount_usage_parses_as_kn_cores() {
        // Kn-dev spec p9/11 R10.
        assert_eq!(
            parse(&["kn", "org-tree", "recount-usage", "tenant-a"]),
            Command::OrgTree {
                command: OrgTreeCommand::RecountUsage {
                    tenant: "tenant-a".into()
                }
            }
        );
    }

    #[test]
    fn outbox_dead_parses_as_kn_cores() {
        let id = "019a3f6e-0000-7000-8000-000000000001";
        assert_eq!(
            parse(&["kn", "outbox", "dead", "list", "--limit", "5"]),
            Command::Outbox {
                command: OutboxCommand::Dead {
                    command: DeadCommand::List { limit: 5 }
                }
            }
        );
        assert_eq!(
            parse(&["kn", "outbox", "dead", "discard", id]),
            Command::Outbox {
                command: OutboxCommand::Dead {
                    command: DeadCommand::Discard {
                        id: id.parse().unwrap()
                    }
                }
            }
        );
        let e = Cli::try_parse_from(["kn", "outbox", "dead", "replay", "not-a-uuid"]).unwrap_err();
        assert_eq!(e.exit_code(), 2);
    }

    #[test]
    fn events_dead_parses_as_kn_cores() {
        assert_eq!(
            parse(&["kn", "events", "dead", "list", "--limit", "5"]),
            Command::Events {
                command: EventsCommand::Dead {
                    command: DeadCommand::List { limit: 5 }
                }
            }
        );
    }

    #[test]
    fn streams_sync_parses_as_kn_cores() {
        assert_eq!(
            parse(&["kn", "streams", "sync"]),
            Command::Streams {
                command: StreamsCommand::Sync
            }
        );
    }

    #[test]
    fn unknown_subcommand_is_a_usage_error() {
        let e = Cli::try_parse_from(["kn", "bogus"]).unwrap_err();
        assert_eq!(e.exit_code(), 2);
    }
}
