//! `kn`: every Kelta Next service in one process (the all-in-one topology).
//!
//! It is built from the same crates and the same `Service` values as the split binaries; the
//! only difference is the list in [`services`] (spec p1/01, C17). Dev, CI and small self-hosted
//! installs run it with one Postgres and one NATS.

pub mod cli;

use std::process::ExitCode;

use kn_config::Bootstrap;
use kn_service::{BuildInfo, Service};

/// Name and version of the `kn` binary.
pub const BUILD: BuildInfo = BuildInfo {
    name: "kn",
    version: env!("CARGO_PKG_VERSION"),
};

/// Every split binary and the services it runs. `kn` runs their union.
pub const SPLIT_BINARIES: &[(&str, &[&str])] = &[(kn_core::BUILD.name, kn_core::SERVICE_NAMES)];

/// The services `kn` runs. Identity (p1/09a) and edge (p1/10) join here, each through its own
/// `service()` function, and their split binaries join [`SPLIT_BINARIES`].
pub fn services(bootstrap: &Bootstrap) -> Vec<Service> {
    vec![kn_core::service(bootstrap)]
}

/// Applies every service's schema migrations, in dependency order.
pub fn migrate(bootstrap: &Bootstrap) -> ExitCode {
    kn_core::migrate(bootstrap)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::collections::BTreeSet;

    use super::*;

    #[test]
    fn all_in_one_runs_the_union_of_split_services() {
        let bootstrap = Bootstrap::from_vars([
            ("DATABASE_URL", "postgres://kelta@db/kelta"),
            ("NATS_URL", "nats://nats:4222"),
            ("KELTA_ENCRYPTION_KEY", "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8="),
        ])
        .unwrap();
        let all_in_one: Vec<&str> = services(&bootstrap).iter().map(Service::name).collect();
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
}
