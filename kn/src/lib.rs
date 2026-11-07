//! `kn`: every Kelta Next service in one process (the all-in-one topology).
//!
//! It is built from the same crates and the same `Service` values as the split binaries; the
//! only difference is the list in [`services`] (spec p1/01, C17). Dev, CI and small self-hosted
//! installs run it with one Postgres and one NATS. The edge holds `SERVER_PORT`; core and
//! identity serve a loopback listener only the edge calls ([`serve`], spec p1/01 Q10).

pub mod cli;
pub mod config_export;
pub mod identity_commands;
pub mod serve;

use std::process::ExitCode;

use kn_config::ServiceVars;
use kn_core::tenancy::CoreSegments;
use kn_db::migrate::{Migrations, Step};
use kn_service::BuildInfo;

pub use serve::{Listeners, ServeConfig, config_from, read_config, services};

/// Name and version of the `kn` binary.
pub const BUILD: BuildInfo = BuildInfo {
    name: "kn",
    version: env!("CARGO_PKG_VERSION"),
};

/// The command that migrates `kn`'s schema; each service's schema check names it while the
/// schema is behind.
pub const MIGRATE_COMMAND: &str = "kn migrate";

/// The services of the split `kn-edge` binary: [`kn_edge::service`] names its one service after
/// the binary.
pub const EDGE_SERVICE_NAMES: &[&str] = &[kn_edge::BUILD.name];

/// The `KN_*` names `kn`'s commands accept besides kn-sdk-rust's own: kn-identity's and
/// kn-edge's, so `serve`, `migrate`, `outbox` and `streams` all run with the `kn` container's
/// environment. Any other unknown `KN_*` name still exits `78`.
pub const DECLARED_VARS: &[ServiceVars] = &[
    kn_identity::config::VARS,
    kn_notify::config::VARS,
    kn_edge_core::bootstrap::VARS,
    ServiceVars {
        service: "kn",
        vars: &[kn_config::VarSpec {
            name: "KN_NOTIFY_INTERNAL_URL",
            required: false,
            default: None,
            secret: false,
            format: "not accepted by kn serve; Notify is in process",
        }],
    },
];

/// Every split binary and the services it runs. `kn` runs their union ([`services`]).
pub const SPLIT_BINARIES: &[(&str, &[&str])] = &[
    (kn_core::BUILD.name, kn_core::SERVICE_NAMES),
    (kn_identity::BUILD.name, kn_identity::SERVICE_NAMES),
    (kn_notify::BUILD.name, kn_notify::SERVICE_NAMES),
    (kn_edge::BUILD.name, EDGE_SERVICE_NAMES),
];

/// Every service's migrations, in dependency order: core first, then each module, whose
/// migrations may reference core tables but never the reverse (spec p1/02, Q7).
pub fn migrations() -> Vec<Migrations> {
    vec![
        kn_core::schema::migrations(),
        kn_identity::migrate::migrations(),
        kn_notify::migrate::migrations(),
    ]
}

/// Every service's post-migrate steps, in the same order as [`migrations`], on the NATS servers
/// of `nats`, with the reserved slugs of `segments` (the issuer base's, spec p1/10 Q7): the core's
/// `provision-streams` comes first (spec p1/05, C15; it also provisions
/// `KN_REVOCATIONS`), then identity's `provision-identity-buckets` (spec p1/09a; from p1/09b it
/// also provisions `KN_IDENTITY_TICKETS` and, idempotently, `KN_REVOCATIONS`). The edge has no
/// schema and no step of its own: core's steps write its routes, route policies and settings
/// (kn-core vendors the kn-edge package) and provision `KN_REVOCATIONS` (spec p1/10).
pub fn steps(nats: kn_config::Nats, segments: CoreSegments) -> Vec<Step> {
    let mut steps = kn_core::migrate::steps(nats.clone(), BUILD.name, segments);
    steps.extend(kn_identity::migrate::steps(nats.clone(), BUILD.name));
    steps.extend(kn_notify::migrate::steps(nats, BUILD.name));
    steps
}

/// The `migrate` subcommand: reads only the `DATABASE_*` and `NATS_*` values and the optional
/// issuer base `KELTA_AUTH_ISSUER_URI` (for the reserved slugs), accepting the `KN_*` names of
/// [`DECLARED_VARS`], so it runs in the `kn` container too; applies [`migrations`] and runs [`steps`].
/// Exit `0` when everything succeeded, `1` otherwise, `78` on a config problem.
pub fn migrate() -> ExitCode {
    kn_core::migrate::run_with(BUILD, migrations(), steps, DECLARED_VARS)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::collections::BTreeSet;

    use kn_service::Service;

    use super::*;

    #[tokio::test]
    async fn all_in_one_runs_the_union_of_split_services() {
        let all_in_one: Vec<&str> = serve::tests::wired_services().iter().map(Service::name).collect();
        let split: BTreeSet<&str> = SPLIT_BINARIES
            .iter()
            .flat_map(|(_, names)| names.iter().copied())
            .collect();
        assert_eq!(
            all_in_one.iter().copied().collect::<BTreeSet<_>>(),
            split,
            "kn must run exactly the split binaries' services"
        );
        assert_eq!(
            all_in_one.len(),
            split.len(),
            "a service is wired twice: {all_in_one:?}"
        );
    }

    #[test]
    fn the_edge_declaration_lists_every_edge_variable() {
        let declared: BTreeSet<&str> = kn_edge_core::bootstrap::VARS.vars.iter().map(|v| v.name).collect();
        let named: BTreeSet<&str> = kn_edge_core::bootstrap::NAMES.into_iter().collect();
        assert_eq!(declared, named);
        assert_eq!(
            declared.len(),
            kn_edge_core::bootstrap::VARS.vars.len(),
            "a name is declared twice"
        );
        assert_eq!(kn_config::check_declared(DECLARED_VARS), Vec::<String>::new());
    }

    /// Spec p2/21 R17: `kn` embeds kn-core's `protection` commands, parsed as kn-core's and run
    /// with this binary's declared names, so they work in the `kn` container.
    #[test]
    fn protection_commands_are_declared() {
        use clap::Parser;
        use kn_core::protection::ProtectionCommand;

        let parse = |args: &[&str]| cli::Cli::try_parse_from(args).unwrap().command();
        assert_eq!(
            parse(&["kn", "protection", "key-id"]),
            cli::Command::Protection {
                command: ProtectionCommand::KeyId
            }
        );
        assert_eq!(
            parse(&["kn", "protection", "status", "--tenant", "acme", "--json"]),
            cli::Command::Protection {
                command: ProtectionCommand::Status {
                    tenant: Some("acme".to_owned()),
                    json: true
                }
            }
        );
        assert_eq!(kn_config::check_declared(DECLARED_VARS), Vec::<String>::new());
    }

    #[test]
    fn migrations_start_with_core_and_name_each_repo_once() {
        let repos: Vec<&str> = migrations().iter().map(Migrations::repo).collect();
        assert_eq!(
            repos,
            ["core", "identity", "notify"],
            "module migration order: {repos:?}"
        );
        assert_eq!(
            repos.iter().collect::<BTreeSet<_>>().len(),
            repos.len(),
            "a repo's migrations are listed twice: {repos:?}"
        );
    }
}
