//! `kn`: every Kelta Next service in one process (the all-in-one topology).
//!
//! It is built from the same crates and the same `Service` values as the split binaries; the
//! only difference is the list in [`services`] (spec p1/01, C17). Dev, CI and small self-hosted
//! installs run it with one Postgres and one NATS.

pub mod cli;

use std::process::ExitCode;

use kn_config::Bootstrap;
use kn_db::migrate::{Migrations, Step};
use kn_service::{BoxError, BuildInfo, Service};

/// Name and version of the `kn` binary.
pub const BUILD: BuildInfo = BuildInfo {
    name: "kn",
    version: env!("CARGO_PKG_VERSION"),
};

/// The command that migrates `kn`'s schema; each service's schema check names it while the
/// schema is behind.
pub const MIGRATE_COMMAND: &str = "kn migrate";

/// Every split binary and the services it runs. `kn` runs their union.
pub const SPLIT_BINARIES: &[(&str, &[&str])] = &[(kn_core::BUILD.name, kn_core::SERVICE_NAMES)];

/// The services `kn` runs. Identity (p1/09a) and edge (p1/10) join here, each through its own
/// `service()` function, and their split binaries join [`SPLIT_BINARIES`]. Call it inside a
/// tokio runtime: the database pools connect lazily.
pub fn services(bootstrap: &Bootstrap) -> Result<Vec<Service>, BoxError> {
    Ok(vec![kn_core::service(bootstrap, BUILD.name, MIGRATE_COMMAND)?])
}

/// Every service's migrations, in dependency order: core first, then each module, whose
/// migrations may reference core tables but never the reverse (spec p1/02, Q7).
pub fn migrations() -> Vec<Migrations> {
    vec![kn_core::schema::migrations()]
}

/// Every service's post-migrate steps, in the same order as [`migrations`], on the NATS servers
/// of `nats`: the core's `provision-streams` comes first (spec p1/05, C15).
pub fn steps(nats: kn_config::Nats) -> Vec<Step> {
    kn_core::migrate::steps(nats, BUILD.name)
}

/// The `migrate` subcommand: reads only the `DATABASE_*` and `NATS_*` values, applies
/// [`migrations`] and runs [`steps`]. Exit `0` when everything succeeded, `1` otherwise, `78` on
/// a config problem.
pub fn migrate() -> ExitCode {
    kn_core::migrate::run(BUILD, migrations(), steps)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::collections::BTreeSet;

    use super::*;

    #[tokio::test]
    async fn all_in_one_runs_the_union_of_split_services() {
        let key = kn_service::assertion::testing::TestSigner::new().public_key_pem();
        let bootstrap = Bootstrap::from_vars([
            ("DATABASE_URL", "postgres://kelta@db/kelta"),
            ("NATS_URL", "nats://nats:4222"),
            ("KELTA_ENCRYPTION_KEY", "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8="),
            ("KN_INTERNAL_TOKEN", "dev-internal-token-0123456789abcdef"),
            ("KN_ASSERTION_PUBLIC_KEYS", key.as_str()),
        ])
        .unwrap();
        let all_in_one: Vec<&str> = services(&bootstrap).unwrap().iter().map(Service::name).collect();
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
