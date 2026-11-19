//! kn-identity's one-shot commands in `kn` (spec p1/09a → Bootstrap, Clients; kn-dev spec p5/05
//! C5, C11): `kn bootstrap`, `kn identity-client-secret`, `kn identity-mfa-rewrap` and
//! `kn identity-mfa-reset`.
//!
//! Security path (rule 10; `.github/CODEOWNERS`). This file only parses the arguments, with
//! kn-identity-admin's own clap types, and calls kn-identity-admin's runners: the config, the
//! database work, the `0600` output files and the exit codes are kn-identity's, tested there.
//! Neither command prints a password, a claim link or a client secret.
//!
//! A split install runs `kn bootstrap` from the `kn` image as a Job, after `kn-core migrate` and
//! `kn-identity migrate` (spec p1/06 → the provision-and-grant command).

use std::process::ExitCode;

use clap::Subcommand;
use kn_identity_admin::bootstrap::BootstrapArgs;
use kn_identity_admin::clients::ClientSecretArgs;
use kn_identity_admin::mfa::{MfaResetArgs, MfaRewrapArgs};

/// A kn-identity command of `kn`.
#[derive(Debug, Clone, PartialEq, Eq, Subcommand)]
pub enum IdentityCommand {
    /// Provision the first tenant, grant its admin the platform-admin role when no one holds it,
    /// and give that admin a first credential (KELTA_BOOTSTRAP_ADMIN_PASSWORD or
    /// --claim-link-out). A rerun changes nothing that exists.
    Bootstrap(BootstrapArgs),
    /// Set a confidential OAuth client's secret; the secret goes only to the new file --out.
    IdentityClientSecret(ClientSecretArgs),
    /// Rewrap every TOTP seed a previous KELTA_ENCRYPTION_KEY sealed under the current key; prints
    /// the counts and exits 1 while any seed is unreadable (keep the previous key until it is 0).
    IdentityMfaRewrap(MfaRewrapArgs),
    /// Break-glass: remove a user's second factor and end their sessions, audited with actor
    /// `operator` (for a tenant whose admins cannot sign in). Needs the serve environment.
    IdentityMfaReset(MfaResetArgs),
}

impl IdentityCommand {
    /// Runs the command as `kn`: exit `0` done, `1` refused or failed, `78` a config problem.
    pub fn run(&self) -> ExitCode {
        match self {
            Self::Bootstrap(args) => kn_identity_admin::bootstrap::main_with(
                args,
                crate::BUILD,
                crate::MIGRATE_COMMAND,
                crate::DECLARED_VARS,
            ),
            Self::IdentityClientSecret(args) => {
                kn_identity_admin::clients::main_with(args, crate::BUILD, crate::MIGRATE_COMMAND, crate::DECLARED_VARS)
            }
            Self::IdentityMfaRewrap(args) => kn_identity_admin::mfa::rewrap_main_with(
                args,
                crate::BUILD,
                crate::MIGRATE_COMMAND,
                crate::DECLARED_VARS,
            ),
            Self::IdentityMfaReset(args) => {
                kn_identity_admin::mfa::reset_main_with(args, crate::BUILD, "kn", crate::DECLARED_VARS)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::path::PathBuf;

    use clap::Parser;

    use super::*;
    use crate::cli::{Cli, Command};

    fn parse(args: &[&str]) -> Command {
        Cli::try_parse_from(args).unwrap().command()
    }

    #[test]
    fn bootstrap_parses_as_kn_identity_admins() {
        assert_eq!(
            parse(&["kn", "bootstrap"]),
            Command::Identity(IdentityCommand::Bootstrap(BootstrapArgs::default()))
        );
        assert_eq!(
            parse(&[
                "kn",
                "bootstrap",
                "--claim-link-out",
                "/run/link",
                "--reset-admin-credential"
            ]),
            Command::Identity(IdentityCommand::Bootstrap(BootstrapArgs {
                claim_link_out: Some(PathBuf::from("/run/link")),
                reset_admin_credential: true,
            }))
        );
        let e = Cli::try_parse_from(["kn", "bootstrap", "--reset-admin-credential"]).unwrap_err();
        assert_eq!(e.exit_code(), 2, "a reset needs --claim-link-out");
    }

    #[test]
    fn identity_client_secret_needs_out() {
        assert_eq!(
            parse(&["kn", "identity-client-secret", "reporting", "--out", "/run/secret"]),
            Command::Identity(IdentityCommand::IdentityClientSecret(ClientSecretArgs {
                client_id: "reporting".to_owned(),
                out: PathBuf::from("/run/secret"),
            }))
        );
        let e = Cli::try_parse_from(["kn", "identity-client-secret", "reporting"]).unwrap_err();
        assert_eq!(e.exit_code(), 2, "the secret is never printed: --out is required");
    }

    /// Kn-dev spec p5/05 C5, C11: the two MFA runners parse as kn-identity-admin's.
    #[test]
    fn identity_mfa_runners_parse() {
        assert_eq!(
            parse(&["kn", "identity-mfa-rewrap"]),
            Command::Identity(IdentityCommand::IdentityMfaRewrap(MfaRewrapArgs {}))
        );
        let user = uuid::Uuid::nil();
        assert_eq!(
            parse(&[
                "kn",
                "identity-mfa-reset",
                "--tenant",
                "acme",
                "--user",
                &user.to_string()
            ]),
            Command::Identity(IdentityCommand::IdentityMfaReset(MfaResetArgs {
                tenant: "acme".to_owned(),
                user,
            }))
        );
        let e = Cli::try_parse_from(["kn", "identity-mfa-reset", "--tenant", "acme"]).unwrap_err();
        assert_eq!(e.exit_code(), 2, "a reset names the user");
    }
}
