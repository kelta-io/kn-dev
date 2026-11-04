//! The split binary's commands: `serve` (the default) and `migrate`.

use std::process::ExitCode;

use clap::{Parser, Subcommand};

use crate::config::{Topology, read_split};

/// `kn-identity [serve|migrate]`.
#[derive(Debug, Parser)]
#[command(name = "kn-identity", version)]
pub struct Cli {
    /// The command; `serve` when omitted.
    #[command(subcommand)]
    pub command: Option<Command>,
}

/// The commands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Subcommand)]
pub enum Command {
    /// Serve until a signal. Never migrates.
    Serve,
    /// Apply the `identity` schema's migrations and provision the KV buckets, then exit.
    Migrate,
}

impl Cli {
    /// The command to run.
    pub fn command(&self) -> Command {
        self.command.unwrap_or(Command::Serve)
    }
}

/// The binary's `main`.
pub fn main() -> ExitCode {
    let cli = match Cli::try_parse() {
        Ok(cli) => cli,
        Err(e) => {
            let code = e.exit_code();
            let _ = e.print();
            return ExitCode::from(u8::try_from(code).unwrap_or(2));
        }
    };
    match cli.command() {
        Command::Serve => {
            let (bootstrap, identity) = match read_split() {
                Ok(configs) => configs,
                Err(code) => return code,
            };
            kn_service::serve(crate::BUILD, &bootstrap, |b| {
                Ok(vec![crate::service(
                    b,
                    &identity,
                    Topology::Split,
                    crate::BUILD.name,
                    crate::migrate::MIGRATE_COMMAND,
                )?])
            })
        }
        Command::Migrate => crate::migrate::main(),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use base64::Engine as _;
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;
    use kn_config::Bootstrap;

    use super::*;
    use crate::config::{IdentityConfig, VARS};
    use crate::keys::testing::jwk_set;
    use crate::testing::INTERNAL_TOKEN;

    pub(crate) fn configs(topology: Topology) -> (Bootstrap, IdentityConfig) {
        let key = kn_service::assertion::testing::TestSigner::new().public_key_pem();
        let vars = vec![
            ("DATABASE_URL", "postgres://kelta@db/kelta".to_owned()),
            ("NATS_URL", "nats://nats:4222".to_owned()),
            (
                "KELTA_ENCRYPTION_KEY",
                "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8=".to_owned(),
            ),
            ("KN_INTERNAL_TOKEN", INTERNAL_TOKEN.to_owned()),
            ("KN_ASSERTION_PUBLIC_KEYS", key),
            ("KELTA_AUTH_ISSUER_URI", "https://auth.example.test".to_owned()),
            ("JWK_SET", jwk_set()),
            ("KN_IDENTITY_HASH_KEY", URL_SAFE_NO_PAD.encode([7_u8; 32])),
            ("KN_CORE_URL", "http://core:8080".to_owned()),
            ("KN_NOTIFY_INTERNAL_URL", "http://notify:8081".to_owned()),
            ("KN_IDENTITY_INTERNAL_PORT", "8081".to_owned()),
        ];
        let vars: std::collections::BTreeMap<String, String> =
            vars.into_iter().map(|(k, v)| (k.to_owned(), v)).collect();
        let bootstrap = Bootstrap::from_vars_with(vars.clone(), &[VARS]).unwrap();
        let mut vars = vars;
        let notify_loopback = if topology == Topology::AllInOne {
            vars.remove(crate::config::NOTIFY_INTERNAL_URL);
            Some(url::Url::parse("http://127.0.0.1:8080").unwrap())
        } else {
            None
        };
        let identity =
            IdentityConfig::from_vars(&vars, topology, bootstrap.server_port, None, notify_loopback).unwrap();
        (bootstrap, identity)
    }

    // The pool and the NATS client connect lazily, but need a runtime to exist in.
    #[tokio::test]
    async fn serve_is_default_and_never_migrates() {
        assert_eq!(Cli::try_parse_from(["kn-identity"]).unwrap().command(), Command::Serve);
        assert_eq!(
            Cli::try_parse_from(["kn-identity", "migrate"]).unwrap().command(),
            Command::Migrate
        );
        let (bootstrap, identity) = configs(Topology::Split);
        let service = crate::service(
            &bootstrap,
            &identity,
            Topology::Split,
            crate::BUILD.name,
            crate::migrate::MIGRATE_COMMAND,
        )
        .unwrap();
        let wired: Vec<&str> = service
            .startup_task_names()
            .into_iter()
            .chain(service.background_task_names())
            .collect();
        assert!(
            wired
                .iter()
                .all(|name| !name.contains("migrat") && !name.contains("provision")),
            "serve wiring runs a migrator: {wired:?}"
        );
        assert!(wired.contains(&crate::internal::LISTENER), "{wired:?}");
        assert!(
            service
                .routes()
                .table()
                .iter()
                .all(|e| !e.path.starts_with("/internal")),
            "the split public listener serves no internal route"
        );
    }

    #[tokio::test]
    async fn all_in_one_merges_the_internal_route() {
        let (bootstrap, mut identity) = configs(Topology::AllInOne);
        identity.internal_port = None;
        let service = crate::service(&bootstrap, &identity, Topology::AllInOne, "kn", "kn migrate").unwrap();
        assert!(
            service
                .routes()
                .table()
                .iter()
                .any(|e| e.path == crate::internal::JWKS_PATH)
        );
        assert!(!service.background_task_names().contains(&crate::internal::LISTENER));
    }

    #[test]
    fn unknown_subcommand_is_a_usage_error() {
        let e = Cli::try_parse_from(["kn-identity", "bogus"]).unwrap_err();
        assert_eq!(e.exit_code(), 2);
    }
}
