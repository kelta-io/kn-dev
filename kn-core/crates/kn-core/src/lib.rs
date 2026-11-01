//! The Kelta Next core service.
//!
//! [`service`] is the one value the binaries wire: `kn-core` runs it alone (split topology) and
//! kn-dev's `kn` runs it beside identity and edge (all-in-one). Later slices add the core's
//! startup tasks (schema check, registry load), background tasks (outbox relay) and health checks
//! here, and nowhere else.

pub mod cli;
pub mod routes;

use std::process::ExitCode;

use kn_config::Bootstrap;
use kn_service::{BuildInfo, Service};

/// Name of the core service.
pub const SERVICE_NAME: &str = "core";

/// Services the `kn-core` binary runs. The all-in-one binary runs the union of every split
/// binary's list (spec p1/01, C17).
pub const SERVICE_NAMES: &[&str] = &[SERVICE_NAME];

/// Name and version of the `kn-core` binary.
pub const BUILD: BuildInfo = BuildInfo {
    name: "kn-core",
    version: env!("CARGO_PKG_VERSION"),
};

/// The core service.
pub fn service(_bootstrap: &Bootstrap) -> Service {
    Service::new(SERVICE_NAME, routes::routes())
}

/// Applies the core's schema migrations. This build has none: slice p1/02 adds the baseline
/// schema and the migrate job.
pub fn migrate(_bootstrap: &Bootstrap) -> ExitCode {
    eprintln!("kn-core migrate: this build has no migrations (slice p1/02 adds them)");
    ExitCode::SUCCESS
}
