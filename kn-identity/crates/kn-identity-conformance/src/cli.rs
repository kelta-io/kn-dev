//! The commands, in the order `conformance/run.sh` runs them: `migrate`, `bootstrap`,
//! `seed-clients`, `client-secret` (once per confidential client), then `serve`.

use std::process::ExitCode;

use clap::{Parser, Subcommand};
use kn_db::migrate::{Migrations, Step};
use kn_identity_admin::bootstrap::BootstrapArgs;
use kn_identity_admin::clients::ClientSecretArgs;
use kn_service::BuildInfo;

use crate::seed::SeedArgs;
use crate::serve::ServeArgs;

/// The binary.
pub const BUILD: BuildInfo = BuildInfo {
    name: "kn-identity-conformance",
    version: env!("CARGO_PKG_VERSION"),
};

/// What a schema or bucket that is behind tells the operator to run.
pub const MIGRATE_COMMAND: &str = "kn-identity-conformance migrate";

/// `kn-identity-conformance`.
#[derive(Debug, Parser)]
#[command(
    name = "kn-identity-conformance",
    about = "Test only: kn-core and kn-identity behind a TLS test edge, for the OpenID conformance suite"
)]
pub struct Cli {
    /// The command.
    #[command(subcommand)]
    pub command: Command,
}

/// The commands.
#[derive(Debug, Clone, PartialEq, Eq, Subcommand)]
pub enum Command {
    /// `kn migrate`: core's and kn-identity's schemas, then their steps (streams, core package,
    /// KV buckets). Reads the DATABASE_* and NATS_* values.
    Migrate,
    /// `kn bootstrap`: the tenant, its admin's platform-admin grant and the admin's first
    /// credential.
    Bootstrap(BootstrapArgs),
    /// Test only: installs kn-identity's setting definitions in core's settings tables and writes
    /// the platform value of identity.clients. Run it before `serve`.
    SeedClients(SeedArgs),
    /// `kn identity-client-secret`: a confidential client's secret, written only to --out.
    ClientSecret(ClientSecretArgs),
    /// kn-core and kn-identity in one process (as `kn serve`) behind the TLS test edge.
    Serve(ServeArgs),
}

/// Parses the arguments (a usage error exits `2`) and runs the command.
pub fn main() -> ExitCode {
    match Cli::parse().command {
        Command::Migrate => migrate(),
        Command::Bootstrap(args) => kn_identity_admin::bootstrap::main(&args, BUILD, MIGRATE_COMMAND),
        Command::SeedClients(args) => crate::seed::main(&args),
        Command::ClientSecret(args) => kn_identity_admin::clients::main(&args, BUILD, MIGRATE_COMMAND),
        Command::Serve(args) => crate::serve::main(&args),
    }
}

/// The schema sets `kn migrate` applies: core first, then kn-identity.
pub fn migrations() -> Vec<Migrations> {
    vec![kn_core::schema::migrations(), kn_identity::migrate::migrations()]
}

/// The steps `kn migrate` runs after the schemas: core's (with the reserved path segments,
/// `segments`), then kn-identity's.
pub fn steps(nats: kn_config::Nats, segments: kn_core::tenancy::CoreSegments) -> Vec<Step> {
    let mut steps = kn_core::migrate::steps(nats.clone(), BUILD.name, segments);
    steps.extend(kn_identity::migrate::steps(nats, BUILD.name));
    steps
}

/// `kn migrate`'s run: the `DATABASE_*` and `NATS_*` values, accepting kn-identity's declared
/// variables next to them.
fn migrate() -> ExitCode {
    kn_core::migrate::run_with(BUILD, migrations(), steps, &[kn_identity::config::VARS])
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::path::PathBuf;

    use super::*;

    fn parse(args: &[&str]) -> Command {
        Cli::try_parse_from(args).unwrap().command
    }

    #[test]
    fn commands_parse_as_kn_and_kn_identity_admin_do() {
        assert_eq!(parse(&["h", "migrate"]), Command::Migrate);
        assert_eq!(parse(&["h", "bootstrap"]), Command::Bootstrap(BootstrapArgs::default()));
        assert_eq!(
            parse(&["h", "client-secret", "c1", "--out", "/run/c1"]),
            Command::ClientSecret(ClientSecretArgs {
                client_id: "c1".to_owned(),
                out: PathBuf::from("/run/c1"),
            })
        );
        assert_eq!(
            parse(&["h", "seed-clients", "/etc/clients.json"]),
            Command::SeedClients(SeedArgs {
                file: PathBuf::from("/etc/clients.json"),
            })
        );
        assert_eq!(
            parse(&["h", "serve", "--tls-cert", "/c.pem", "--tls-key", "/k.pem"]),
            Command::Serve(ServeArgs {
                tls_cert: PathBuf::from("/c.pem"),
                tls_key: PathBuf::from("/k.pem"),
                edge_port: 8443,
            })
        );
        let e = Cli::try_parse_from(["h", "client-secret", "c1"]).unwrap_err();
        assert_eq!(e.exit_code(), 2, "the secret is never printed: --out is required");
    }

    #[test]
    fn migrations_are_kn_migrates_core_first() {
        let repos: Vec<&str> = migrations().iter().map(Migrations::repo).collect();
        assert_eq!(repos.first(), Some(&"core"), "{repos:?}");
        assert_eq!(repos.len(), 2, "{repos:?}");
    }
}
