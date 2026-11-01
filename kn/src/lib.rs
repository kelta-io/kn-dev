//! `kn`: every Kelta Next service in one process (the all-in-one topology).
//!
//! It is built from the same crates and the same `Service` values as the split binaries; the
//! only difference is the list in [`services`] (spec p1/01, C17). Dev, CI and small self-hosted
//! installs run it with one Postgres and one NATS.

pub mod cli;
pub mod identity_commands;

use std::collections::BTreeMap;
use std::process::ExitCode;

use kn_config::{Bootstrap, ConfigErrors, EXIT_CONFIG};
use kn_core::tenancy::CoreSegments;
use kn_db::migrate::{Migrations, Step};
use kn_identity::config::{IdentityConfig, Topology};
use kn_service::{BoxError, BuildInfo, Service};
use url::Url;

/// Name and version of the `kn` binary.
pub const BUILD: BuildInfo = BuildInfo {
    name: "kn",
    version: env!("CARGO_PKG_VERSION"),
};

/// The command that migrates `kn`'s schema; each service's schema check names it while the
/// schema is behind.
pub const MIGRATE_COMMAND: &str = "kn migrate";

/// Every split binary and the services it runs. `kn` runs their union.
pub const SPLIT_BINARIES: &[(&str, &[&str])] = &[
    (kn_core::BUILD.name, kn_core::SERVICE_NAMES),
    (kn_identity::BUILD.name, kn_identity::SERVICE_NAMES),
];

/// The services `kn` runs: core and identity (p1/09a). The edge (p1/10) joins here through its
/// own `service()` function, and its split binary joins [`SPLIT_BINARIES`]. Identity runs in the
/// all-in-one topology: its internal route joins the one listener next to core's `/internal/**`.
/// Core reserves the first segment of identity's issuer base path as a tenant slug (spec p1/10
/// Q7). Call it inside a tokio runtime: the database pools connect lazily.
pub fn services(bootstrap: &Bootstrap, identity: &IdentityConfig) -> Result<Vec<Service>, BoxError> {
    Ok(vec![
        kn_core::service(
            bootstrap,
            CoreSegments::new(Some(identity.issuer.path())),
            BUILD.name,
            MIGRATE_COMMAND,
        )?,
        kn_identity::service(bootstrap, identity, Topology::AllInOne, BUILD.name, MIGRATE_COMMAND)?,
    ])
}

/// The two configs of `kn serve` from the same variables: [`Bootstrap`], which accepts the
/// `KN_*` names kn-identity declares ([`kn_identity::config::VARS`]) and still refuses any other
/// unknown one, then [`IdentityConfig`], which reads only its own. Identity reaches core on
/// `SERVER_PORT` of the loopback address unless `KN_CORE_URL` is set. Every problem of both, never
/// a value.
pub fn config_from<I, K, V>(vars: I) -> Result<(Bootstrap, IdentityConfig), Vec<ConfigErrors>>
where
    I: IntoIterator<Item = (K, V)>,
    K: Into<String>,
    V: Into<String>,
{
    let vars: BTreeMap<String, String> = vars.into_iter().map(|(k, v)| (k.into(), v.into())).collect();
    let bootstrap = Bootstrap::from_vars_with(vars.clone(), &[kn_identity::config::VARS]);
    let port = bootstrap.as_ref().map_or(8080, |b| b.server_port);
    let loopback = Url::parse(&format!("http://127.0.0.1:{port}")).ok();
    let identity = IdentityConfig::from_vars(&vars, Topology::AllInOne, port, loopback);
    match (bootstrap, identity) {
        (Ok(b), Ok(i)) => Ok((b, i)),
        (b, i) => Err([b.err(), i.err()].into_iter().flatten().collect()),
    }
}

/// [`config_from`] on the process environment; a problem prints one line each and exits `78`.
pub fn read_config() -> Result<(Bootstrap, IdentityConfig), ExitCode> {
    config_from(kn_identity::config::env_vars()).map_err(|problems| {
        for errors in problems {
            for line in errors.to_string().lines() {
                eprintln!("config error: {line}");
            }
        }
        ExitCode::from(EXIT_CONFIG)
    })
}

/// Every service's migrations, in dependency order: core first, then each module, whose
/// migrations may reference core tables but never the reverse (spec p1/02, Q7).
pub fn migrations() -> Vec<Migrations> {
    vec![kn_core::schema::migrations(), kn_identity::migrate::migrations()]
}

/// Every service's post-migrate steps, in the same order as [`migrations`], on the NATS servers
/// of `nats`, with the reserved slugs of `segments` (the issuer base's, spec p1/10 Q7): the core's `provision-streams` comes first (spec p1/05, C15; it also provisions
/// `KN_REVOCATIONS`), then identity's `provision-identity-buckets` (spec p1/09a; from p1/09b it
/// also provisions `KN_IDENTITY_TICKETS` and, idempotently, `KN_REVOCATIONS`).
pub fn steps(nats: kn_config::Nats, segments: CoreSegments) -> Vec<Step> {
    let mut steps = kn_core::migrate::steps(nats.clone(), BUILD.name, segments);
    steps.extend(kn_identity::migrate::steps(nats, BUILD.name));
    steps
}

/// The `migrate` subcommand: reads only the `DATABASE_*` and `NATS_*` values and the optional
/// issuer base `KELTA_AUTH_ISSUER_URI` (for the reserved slugs), accepting kn-identity's declared
/// `KN_*` names, so it runs in the `kn` container too; applies [`migrations`] and runs [`steps`].
/// Exit `0` when everything succeeded, `1` otherwise, `78` on a config problem.
pub fn migrate() -> ExitCode {
    kn_core::migrate::run_with(BUILD, migrations(), steps, &[kn_identity::config::VARS])
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::collections::BTreeSet;

    use super::*;

    /// Every value `kn serve` needs, with kn-identity's.
    fn serve_vars() -> Vec<(&'static str, String)> {
        vec![
            ("DATABASE_URL", "postgres://kelta@db/kelta".to_owned()),
            ("NATS_URL", "nats://nats:4222".to_owned()),
            (
                "KELTA_ENCRYPTION_KEY",
                "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8=".to_owned(),
            ),
            ("KN_INTERNAL_TOKEN", "dev-internal-token-0123456789abcdef".to_owned()),
            (
                "KN_ASSERTION_PUBLIC_KEYS",
                kn_service::assertion::testing::TestSigner::new().public_key_pem(),
            ),
            ("KELTA_AUTH_ISSUER_URI", "http://localhost:8080".to_owned()),
            ("JWK_SET", kn_identity::keys::testing::jwk_set()),
            (
                "KN_IDENTITY_HASH_KEY",
                "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8".to_owned(),
            ),
        ]
    }

    #[tokio::test]
    async fn all_in_one_runs_the_union_of_split_services() {
        let (bootstrap, identity) = config_from(serve_vars()).unwrap();
        let all_in_one: Vec<&str> = services(&bootstrap, &identity)
            .unwrap()
            .iter()
            .map(Service::name)
            .collect();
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
    fn identity_reaches_core_on_the_loopback_server_port() {
        let mut vars = serve_vars();
        vars.push(("SERVER_PORT", "9090".to_owned()));
        let (bootstrap, identity) = config_from(vars).unwrap();
        assert_eq!(bootstrap.server_port, 9090);
        assert_eq!(identity.core_url.as_str(), "http://127.0.0.1:9090/");
        assert_eq!(
            identity.internal_port, None,
            "no second listener unless KN_IDENTITY_INTERNAL_PORT is set"
        );
    }

    #[test]
    fn config_names_the_problems_of_both_configs_and_never_a_value() {
        let vars = [
            ("DATABASE_URL", "postgres://kelta@db/kelta"),
            ("KN_IDENTITY_HASH_KEY", "too-short"),
            ("KN_NOT_A_VARIABLE", "x"),
        ];
        let problems: Vec<String> = config_from(vars)
            .unwrap_err()
            .iter()
            .flat_map(|errors| errors.0.iter().map(|e| e.variable.clone()))
            .collect();
        for variable in [
            "NATS_URL",
            "KN_NOT_A_VARIABLE",
            "KELTA_AUTH_ISSUER_URI",
            "JWK_SET",
            "KN_IDENTITY_HASH_KEY",
        ] {
            assert!(
                problems.iter().any(|p| p == variable),
                "{variable} not reported: {problems:?}"
            );
        }
        for problem in config_from(vars).unwrap_err() {
            assert!(
                !problem.to_string().contains("too-short"),
                "a value was printed: {problem}"
            );
        }
    }

    #[test]
    fn migrations_start_with_core_and_name_each_repo_once() {
        let repos: Vec<&str> = migrations().iter().map(Migrations::repo).collect();
        assert_eq!(repos.first(), Some(&"core"), "core migrates first: {repos:?}");
        assert_eq!(
            repos.iter().collect::<BTreeSet<_>>().len(),
            repos.len(),
            "a repo's migrations are listed twice: {repos:?}"
        );
    }
}
