//! kn-identity's one-shot admin commands (spec p1/09a → Bootstrap, Clients): `kn bootstrap`
//! ([`bootstrap`]) grants the first platform admin and gives that admin a first credential, and
//! `kn identity-client-secret` ([`clients`]) sets a confidential client's secret.
//!
//! This is library code of the kn-identity repo (a security repo, rule 10). Only the all-in-one
//! `kn` binary links it; `kn-identity serve` does not. kn-dev's `kn/src/identity_commands.rs`
//! only parses the arguments (each command's `clap::Args` here) and calls [`bootstrap::main`]
//! or [`clients::main`] (spec p1/09a finding 9).
//!
//! Neither command ever writes a claim link, a password or a client secret to stdout, stderr or a
//! log line. A link or a secret goes only to a new file created with mode `0600` (`--out`,
//! `--claim-link-out`), which a failure removes again.

pub mod bootstrap;
pub mod clients;
pub mod mfa;
pub mod out_file;

#[cfg(test)]
mod testing;

use std::fmt::Display;
use std::future::Future;
use std::process::ExitCode;
use std::time::Duration;

use kn_config::{ConfigErrors, EXIT_CONFIG, Telemetry};
use kn_service::BuildInfo;

/// The exit code of a refused or failed run (a config problem exits `78`, a flag error `2`).
pub const EXIT_FAILED: u8 = 1;

/// Prints every config problem, one line each and never a value, and answers exit `78`.
fn config_failure(errors: &ConfigErrors) -> ExitCode {
    for line in errors.to_string().lines() {
        eprintln!("config error: {line}");
    }
    ExitCode::from(EXIT_CONFIG)
}

/// Runs one command's `work` with telemetry to stderr on a current-thread runtime, as
/// `kn migrate` does. `done` reports a success; a failure logs its message and exits `1`.
fn job<T, E: Display>(
    telemetry: &Telemetry,
    build: BuildInfo,
    command: &'static str,
    work: impl Future<Output = Result<T, E>>,
    done: impl FnOnce(&T),
) -> ExitCode {
    let guard = match kn_telemetry::init_to(telemetry, build.name, build.version, kn_telemetry::LogTarget::Stderr) {
        Ok(guard) => guard,
        Err(e) => {
            eprintln!("telemetry: {e}");
            return ExitCode::from(EXIT_FAILED);
        }
    };
    let runtime = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
        Ok(runtime) => runtime,
        Err(e) => {
            tracing::error!(error = %e, "cannot start the tokio runtime");
            return ExitCode::from(EXIT_FAILED);
        }
    };
    let result = runtime.block_on(work);
    drop(runtime);
    let code = match result {
        Ok(value) => {
            done(&value);
            ExitCode::SUCCESS
        }
        Err(e) => {
            tracing::error!(command, problem = %e, "failed");
            ExitCode::from(EXIT_FAILED)
        }
    };
    guard.shutdown(Duration::from_secs(5));
    code
}
