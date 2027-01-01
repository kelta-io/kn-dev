//! The module host's core (Phase 4). **Security path** (CODEOWNERS; kn-dev CLAUDE.md rule 10):
//! module-host code.
//!
//! - Spec p4/01: manifest v2 ([`manifest`]) and the package document ([`package`]) a version
//!   pins (kn-dev spec p4/16: a manifest with a `ui` is refused), the fetch of a version through `kn-egress` ([`fetch`]), the
//!   platform registry and a tenant's own versions ([`store`]), the `module-versions` routes
//!   ([`api`]), the distribution's module seed ([`seed`]) and the `modules.*` settings
//!   ([`settings`]).
//! - Spec p4/02: the two signing rings in the vault ([`ring`], [`keys`], [`signing`]), the
//!   signer and client of module calls ([`call`]) and the principal-token client ([`token`]);
//!   service principals ([`principals`]).
//! - Spec p4/03: a tenant's installs ([`installs`]), the plan of an install, upgrade or uninstall
//!   ([`plan`]), the uninstall's removals ([`uninstall`]), the derived status ([`status`]), the
//!   contributors ([`contributors`]) and the install instruments ([`metrics`]).
//! - Spec p4/06: the routes file's checks at fetch ([`package`]), the routes contributor
//!   ([`contributors::routes`]) and the table of an install's derived routes ([`routes`]); the
//!   route call ([`call::RouteCall`]) and what a module's answer becomes ([`route_answer`]).
//! - Spec p4/07: the port broker and `POST /{slug}/api/port-calls` ([`ports`]); native module
//!   calls at their native addresses ([`native`]).
//! - Kn-dev spec p5/08: a connected app's grants and service principal ([`connected_apps`]).
//! - Kn-dev spec p6/08 C16: module quotas, the definitions a registered version derives and
//!   `POST /{slug}/api/module-quota-consumptions` ([`quotas`]).
//! - Kn-dev spec p5/16: direct module action calls, `GET /{slug}/api/module-actions` and
//!   `POST /{slug}/api/module-action-calls` ([`direct`]).

pub mod actions;
pub mod admission;
pub mod api;
pub mod call;
pub mod connected_apps;
pub mod contributors;
pub mod dead;
pub mod dead_api;
pub mod deliveries;
pub mod direct;
pub mod entitlements;
pub mod fetch;
pub mod health;
pub mod health_api;
pub mod installs;
pub mod jobs;
pub mod keys;
pub mod manifest;
pub mod metrics;
pub mod module_settings;
pub mod native;
pub mod package;
pub mod package_reports;
pub mod plan;
pub mod ports;
pub mod principals;
pub mod publish;
pub mod pure_action;
pub mod quotas;
pub mod ring;
pub mod route_answer;
pub mod routes;
pub mod seed;
pub mod settings;
pub mod signing;
pub mod status;
pub mod store;
pub mod tasks_api;
pub mod token;
pub mod uninstall;
pub mod wasm_settings;

use sha2::{Digest as _, Sha256};

/// Lower-case hex of `bytes`.
pub(crate) fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(char::from(DIGITS[usize::from(byte >> 4)]));
        out.push(char::from(DIGITS[usize::from(byte & 0x0f)]));
    }
    out
}

/// The lower-case hex SHA-256 of `bytes`: every digest of a module version (C9).
pub fn sha256_hex(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

#[cfg(test)]
mod tests {
    #[test]
    fn digests_are_lower_case_hex() {
        assert_eq!(
            super::sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
    }
}
