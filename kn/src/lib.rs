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

/// The `KN_*` names `kn`'s commands accept besides kn-sdk-rust's own: kn-core's
/// (`KN_TLS_EXTRA_CA_FILE`, `KN_NATIVE_MODULE_URLS`, `KN_IDENTITY_INTERNAL_URL`, `KN_WASM_*`,
/// `KN_RENDER_*`, `KN_PREVIEW_SLOTS`),
/// kn-identity's, kn-notify's and kn-edge's, so `serve`, `migrate`, `outbox` and `streams` all run
/// with the `kn` container's environment. A name two services declare is one name (kn-config).
/// `kn serve` still refuses an explicit `KN_NATIVE_MODULE_URLS` (kn-notify is in process, spec
/// p4/07 C16). Any other unknown `KN_*` name exits `78`, `KN_NOTIFY_INTERNAL_URL` among them.
pub const DECLARED_VARS: &[ServiceVars] = &[
    kn_core::config::VARS,
    kn_identity::config::VARS,
    kn_notify::config::VARS,
    kn_observability::config::VARS,
    kn_mcp::config::VARS,
    kn_files::config::VARS,
    kn_edge_core::bootstrap::VARS,
];

/// Every split binary and the services it runs. `kn` runs their union ([`services`]).
pub const SPLIT_BINARIES: &[(&str, &[&str])] = &[
    (kn_core::BUILD.name, kn_core::SERVICE_NAMES),
    (kn_identity::BUILD.name, kn_identity::SERVICE_NAMES),
    (kn_notify::BUILD.name, kn_notify::SERVICE_NAMES),
    (kn_observability::BUILD.name, kn_observability::SERVICE_NAMES),
    (kn_mcp::BUILD.name, kn_mcp::SERVICE_NAMES),
    (kn_files::BUILD.name, kn_files::SERVICE_NAMES),
    (kn_edge::BUILD.name, EDGE_SERVICE_NAMES),
];

/// Every service's migrations, in dependency order: core first, then each module, whose
/// migrations may reference core tables but never the reverse (spec p1/02, Q7).
pub fn migrations() -> Vec<Migrations> {
    vec![
        kn_core::schema::migrations(),
        kn_identity::migrate::migrations(),
        kn_notify::migrate::migrations(),
        kn_files::migrate::migrations(),
    ]
}

/// Every service's post-migrate steps, in the same order as [`migrations`], on the NATS servers
/// of `nats`, with the reserved slugs of `segments` (the issuer base's, spec p1/10 Q7): the core's
/// `provision-streams` comes first (spec p1/05, C15; it also provisions
/// `KN_REVOCATIONS`), then identity's `provision-identity-buckets` (spec p1/09a; from p1/09b it
/// also provisions `KN_IDENTITY_TICKETS` and, idempotently, `KN_REVOCATIONS`), then kn-notify's
/// `provision-notify-stream` and `seed-notify-module` (spec p4/07 C27: kn-notify registers its own
/// module version, `origin: distribution`, through kn-core's `module_seed`), then
/// kn-observability's `seed-module` (spec p5/17 C9), then kn-mcp's `seed-mcp-module` (spec p5/14
/// C21), then kn-files' `provision-files-consumer` and `seed-files-module` (spec p6/04 C1), and last kn-core's
/// `retire-module-ui` (kn-dev spec p4/16 C7, C8), listed in kn-files' steps since they run last in
/// every topology. The edge has no
/// schema and no step of its own: core's steps write its routes, route policies and settings
/// (kn-core vendors the kn-edge package) and provision `KN_REVOCATIONS` (spec p1/10).
pub fn steps(nats: kn_config::Nats, segments: CoreSegments) -> Vec<Step> {
    let mut steps = kn_core::migrate::steps(nats.clone(), BUILD.name, segments);
    steps.extend(kn_identity::migrate::steps(nats.clone(), BUILD.name));
    steps.extend(kn_notify::migrate::steps(nats.clone(), BUILD.name));
    // Kn-dev spec p5/17 C9, C28: kn-observability has no schema; `seed-module` registers its
    // version, after kn-notify's.
    steps.extend(kn_observability::migrate::steps());
    // Kn-dev spec p5/14 C6, C21: kn-mcp has no schema; `seed-mcp-module` registers its version,
    // after kn-notify's.
    steps.extend(kn_mcp::migrate::steps());
    // Kn-dev spec p6/04 C1: kn-files' durable record-delete consumer, then its version, last; then
    // kn-dev spec p4/16's `retire-module-ui`, which needs every seeder's package installed.
    steps.extend(kn_files::migrate::steps(nats, BUILD.name));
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

    /// Spec p10/18 R14, R41: `compose/overlays/kms.yaml` sets the provider and declares the adapter's
    /// endpoint (plain `http` only to loopback) and token under the names core reads, and the
    /// stand-in runs beside `kn` so loopback reaches it.
    #[test]
    fn kms_overlay_declares_the_bootstrap_values() {
        use kn_core::protection::keys::{ENDPOINT_VAR, PROVIDER_VAR, TOKEN_VAR};
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../compose/overlays/kms.yaml");
        let text = std::fs::read_to_string(&path).unwrap();
        let value = |name: &str| {
            text.lines()
                .filter_map(|line| line.trim().strip_prefix(&format!("{name}:")))
                .map(|v| v.trim().trim_matches('"').to_owned())
                .next()
                .unwrap_or_else(|| panic!("the overlay declares {name}"))
        };
        assert_eq!(value(PROVIDER_VAR), "kms");
        let endpoint = value(ENDPOINT_VAR);
        assert!(
            endpoint.starts_with("http://127.0.0.1:") || endpoint.starts_with("https://"),
            "{endpoint}"
        );
        assert!(!value(TOKEN_VAR).is_empty());
        assert!(
            text.contains("network_mode: \"service:kn\""),
            "the stand-in shares kn's network"
        );
        assert!(text.contains("kms-stand-in"));
    }

    /// Spec p5/17 C32: kn-observability is a split binary of its own and a service of `kn`, its
    /// variables are declared, and its `seed-module` step runs after kn-notify's.
    #[tokio::test]
    async fn observability_is_a_split_binary_and_a_service() {
        assert!(SPLIT_BINARIES.iter().any(
            |(binary, names)| *binary == kn_observability::BUILD.name && *names == kn_observability::SERVICE_NAMES
        ));
        assert!(
            DECLARED_VARS
                .iter()
                .any(|vars| vars.service == kn_observability::config::VARS.service)
        );
        let wired: Vec<String> = serve::tests::wired_services()
            .iter()
            .map(|s| s.name().to_owned())
            .collect();
        assert!(
            wired.iter().any(|name| name == kn_observability::SERVICE_NAME),
            "{wired:?}"
        );
    }

    /// Kn-dev spec p6/04 C1: kn-files is a split binary of its own and a service of `kn`, its
    /// variables are declared, its schema migrates after kn-notify's, and its steps run last.
    #[tokio::test]
    async fn serve_composes_kn_files() {
        assert!(
            SPLIT_BINARIES
                .iter()
                .any(|(binary, names)| *binary == kn_files::BUILD.name && *names == kn_files::SERVICE_NAMES)
        );
        assert!(
            DECLARED_VARS
                .iter()
                .any(|vars| vars.service == kn_files::config::VARS.service)
        );
        assert_eq!(
            migrations().last().map(Migrations::repo),
            Some(kn_files::migrate::migrations().repo())
        );
        let wired: Vec<String> = serve::tests::wired_services()
            .iter()
            .map(|s| s.name().to_owned())
            .collect();
        assert!(wired.iter().any(|name| name == kn_files::SERVICE_NAME), "{wired:?}");
    }

    /// Spec p5/14 C20, C21: kn-mcp is a split binary of its own and a service of `kn`, its
    /// variables are declared, its `seed-mcp-module` step runs after kn-notify's, its native
    /// address is on the loopback listener (serve.rs tests), and an explicit
    /// `KN_NATIVE_MODULE_URLS` stays refused.
    #[tokio::test]
    async fn kn_mcp_is_composed() {
        assert!(
            SPLIT_BINARIES
                .iter()
                .any(|(binary, names)| *binary == kn_mcp::BUILD.name && *names == kn_mcp::SERVICE_NAMES)
        );
        assert!(
            DECLARED_VARS
                .iter()
                .any(|vars| vars.service == kn_mcp::config::VARS.service)
        );
        let wired: Vec<String> = serve::tests::wired_services()
            .iter()
            .map(|s| s.name().to_owned())
            .collect();
        assert!(wired.iter().any(|name| name == kn_mcp::SERVICE_NAME), "{wired:?}");
        let nats = kn_config::NatsBootstrap::from_vars([("NATS_URL", "nats://nats:4222")])
            .unwrap()
            .nats;
        let names: Vec<&str> = steps(nats, CoreSegments::new(None)).iter().map(Step::name).collect();
        let at = |name: &str| names.iter().position(|n| *n == name).unwrap();
        assert!(
            at(kn_notify::migrate::SEED_MODULE) < at(kn_mcp::migrate::SEED_MODULE),
            "{names:?}"
        );
        let outbound = serve::tests::outbound_at("127.0.0.1:41000".parse().unwrap());
        assert_eq!(
            outbound.native_modules.get(kn_mcp::package::MODULE_ID),
            Some("http://127.0.0.1:41000/modules/kn-mcp")
        );
        assert!(serve::tests::explicit_native_modules_are_refused());
    }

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
        // Spec p3/05 C6, build note B19: `clear` removes one vault secret that does not open.
        let credential = "0190f5a4-0000-7000-8000-000000000001";
        assert_eq!(
            parse(&["kn", "protection", "clear", "--platform", "--credential", credential]),
            cli::Command::Protection {
                command: ProtectionCommand::Clear {
                    tenant: None,
                    platform: true,
                    collection: None,
                    field: None,
                    part: String::new(),
                    record: None,
                    credential: Some(credential.parse().unwrap()),
                    module_signing_key: None,
                    unmatched_kid: None,
                }
            }
        );
        // Spec p4/02 C2: `clear` removes one module signing key whose private half does not open.
        let key = "0190f5a4-0000-7000-8000-000000000002";
        assert_eq!(
            parse(&["kn", "protection", "clear", "--module-signing-key", key]),
            cli::Command::Protection {
                command: ProtectionCommand::Clear {
                    tenant: None,
                    platform: false,
                    collection: None,
                    field: None,
                    part: String::new(),
                    record: None,
                    credential: None,
                    module_signing_key: Some(key.parse().unwrap()),
                    unmatched_kid: None,
                }
            }
        );
        assert!(
            cli::Cli::try_parse_from([
                "kn",
                "protection",
                "clear",
                "--platform",
                "--tenant",
                "acme",
                "--credential",
                credential
            ])
            .is_err(),
            "--platform and --tenant exclude each other"
        );
        assert_eq!(kn_config::check_declared(DECLARED_VARS), Vec::<String>::new());
    }

    /// Spec p4/02 C3: `kn` embeds kn-core's `modules keys rotate`, parsed as kn-core's and run with
    /// this binary's declared names, so a rotation runs in the `kn` container.
    #[test]
    fn modules_keys_rotate_is_declared() {
        use clap::Parser;
        use kn_core::module_signing::cli::{KeysCommand, ModulesCommand};

        let parse = |args: &[&str]| cli::Cli::try_parse_from(args).map(|cli| cli.command());
        let rotate = |purpose: Option<&str>, emergency: bool, reason: Option<&str>| cli::Command::Modules {
            command: ModulesCommand::Keys {
                command: KeysCommand::Rotate {
                    purpose: purpose.map(str::to_owned),
                    emergency,
                    reason: reason.map(str::to_owned),
                },
            },
        };
        assert_eq!(
            parse(&["kn", "modules", "keys", "rotate"]).unwrap(),
            rotate(None, false, None)
        );
        assert_eq!(
            parse(&[
                "kn",
                "modules",
                "keys",
                "rotate",
                "--purpose",
                "principal-grant",
                "--emergency",
                "--reason",
                "suspected leak",
            ])
            .unwrap(),
            rotate(Some("principal-grant"), true, Some("suspected leak"))
        );
        assert!(
            parse(&["kn", "modules", "keys", "rotate", "--purpose", "other"]).is_err(),
            "the purpose is one of the two rings"
        );
    }

    /// Spec p4/07 C27: core's steps come first, from `provision-streams`, then kn-notify's
    /// `seed-notify-module` right after `provision-notify-stream`, so kn-notify's version is
    /// registered once core's seed and identity's buckets exist; kn-observability's
    /// `seed-module` and kn-mcp's `seed-mcp-module` run last (spec p5/17 C32, p5/14 C21).
    #[test]
    fn steps_end_with_the_modules_registering_their_own_versions() {
        let nats = kn_config::NatsBootstrap::from_vars([("NATS_URL", "nats://nats:4222")])
            .unwrap()
            .nats;
        let names: Vec<&str> = steps(nats, CoreSegments::new(None)).iter().map(Step::name).collect();
        assert_eq!(names.first(), Some(&kn_core::migrate::PROVISION_STREAMS), "{names:?}");
        assert!(names.contains(&kn_core::module_seed::SEED_STEP), "{names:?}");
        assert_eq!(
            names[names.len() - 8..],
            [
                kn_identity::migrate::PROVISION_BUCKETS,
                kn_notify::migrate::PROVISION_STREAM,
                kn_notify::migrate::SEED_MODULE,
                kn_observability::migrate::SEED_MODULE,
                kn_mcp::migrate::SEED_MODULE,
                kn_files::migrate::PROVISION_CONSUMER,
                kn_files::migrate::SEED_MODULE,
                // Kn-dev spec p4/16 C7, C8: after every seeder installed its package.
                kn_core::migrate::RETIRE_MODULE_UI,
            ],
            "{names:?}"
        );
        assert_eq!(
            names.iter().collect::<BTreeSet<_>>().len(),
            names.len(),
            "a step is listed twice: {names:?}"
        );
    }

    #[test]
    fn migrations_start_with_core_and_name_each_repo_once() {
        let repos: Vec<&str> = migrations().iter().map(Migrations::repo).collect();
        assert_eq!(
            repos,
            ["core", "identity", "notify", "files"],
            "module migration order: {repos:?}"
        );
        assert_eq!(
            repos.iter().collect::<BTreeSet<_>>().len(),
            repos.len(),
            "a repo's migrations are listed twice: {repos:?}"
        );
    }
}
