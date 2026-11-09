//! `serve`: kn-core's and kn-identity's services in one process, wired as the all-in-one
//! `kn serve` wires them (identity reaches core on the loopback `SERVER_PORT`), behind the TLS
//! test edge ([`crate::edge`]) on `--edge-port`.
//!
//! The values only this process uses are made here, per process, and never leave it: the test
//! edge's assertion key pair ([`TestSigner`]; its public key is `KN_ASSERTION_PUBLIC_KEYS`), the
//! internal token, the encryption key and identity's RSA-3072 signing key (`JWK_SET`). The
//! environment must not set them ([`GENERATED`]). The values the one-shot commands share with
//! `serve` come from the environment: the `DATABASE_*` and `NATS_*` values,
//! `KELTA_AUTH_ISSUER_URI` (the edge's origin) and `KN_IDENTITY_HASH_KEY`.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

use aws_lc_rs::rsa::KeySize;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use clap::Args;
use kn_config::{Bootstrap, ConfigErrors, EXIT_CONFIG};
use kn_identity::config::{IdentityConfig, JWK_SET, Topology};
use kn_identity::util::{b64url, random_bytes};
use kn_service::assertion::testing::TestSigner;
use url::Url;

use crate::cli::{BUILD, MIGRATE_COMMAND};
use crate::edge::{self, Edge};

/// `KN_ASSERTION_PUBLIC_KEYS`.
pub const ASSERTION_PUBLIC_KEYS: &str = "KN_ASSERTION_PUBLIC_KEYS";
/// `KN_INTERNAL_TOKEN`.
pub const INTERNAL_TOKEN: &str = "KN_INTERNAL_TOKEN";
/// `KELTA_ENCRYPTION_KEY`.
pub const ENCRYPTION_KEY: &str = "KELTA_ENCRYPTION_KEY";

/// The variables `serve` makes for itself.
pub const GENERATED: [&str; 4] = [ASSERTION_PUBLIC_KEYS, INTERNAL_TOKEN, ENCRYPTION_KEY, JWK_SET];

/// The `kid` of the per-process signing key.
pub const KID: &str = "conformance";

/// The arguments of `serve`.
#[derive(Debug, Clone, PartialEq, Eq, Args)]
pub struct ServeArgs {
    /// The test edge's TLS certificate chain (PEM).
    #[arg(long, value_name = "PATH")]
    pub tls_cert: PathBuf,
    /// The test edge's TLS private key (PEM).
    #[arg(long, value_name = "PATH")]
    pub tls_key: PathBuf,
    /// The test edge's port, on every interface.
    #[arg(long, value_name = "PORT", default_value_t = 8443)]
    pub edge_port: u16,
}

/// `serve`: exits `78` on a config problem (never printing a value), `1` when the services or
/// the edge cannot start, else as `kn serve` does.
pub fn main(args: &ServeArgs) -> ExitCode {
    let signer = TestSigner::new();
    let (bootstrap, identity) = match serve_vars(kn_identity::config::env_vars(), &signer)
        .map_err(|set| {
            set.iter()
                .map(|name| format!("{name}: is made by serve; do not set it"))
                .collect::<Vec<_>>()
        })
        .and_then(|vars| {
            config_from(vars).map_err(|problems| {
                problems
                    .iter()
                    .flat_map(|errors| errors.to_string().lines().map(str::to_owned).collect::<Vec<_>>())
                    .collect()
            })
        }) {
        Ok(configs) => configs,
        Err(lines) => {
            for line in lines {
                eprintln!("config error: {line}");
            }
            return ExitCode::from(EXIT_CONFIG);
        }
    };
    let tls = match edge::tls_config(&args.tls_cert, &args.tls_key) {
        Ok(tls) => tls,
        Err(problem) => {
            eprintln!("config error: TLS: {problem}");
            return ExitCode::from(EXIT_CONFIG);
        }
    };
    let edge = match Edge::new(signer, identity.core_url.clone(), bootstrap.internal_token.clone()) {
        Ok(edge) => Arc::new(edge),
        Err(problem) => {
            eprintln!("test edge: {problem}");
            return ExitCode::from(1);
        }
    };
    // Core's field-key ring (spec p2/21), as kn-core's own binary builds it.
    let field_keys = match kn_core::config::field_keys_from_env(bootstrap.encryption_key.expose()) {
        Ok(keys) => Arc::new(keys),
        Err(errors) => {
            for line in errors.to_string().lines() {
                eprintln!("config error: {line}");
            }
            return ExitCode::from(EXIT_CONFIG);
        }
    };
    let port = args.edge_port;
    kn_service::serve(BUILD, &bootstrap, move |bootstrap| {
        // Inside the runtime: bind and spawn the edge before the services start.
        let listener = edge::bind(port)?;
        tracing::info!(port, "test edge: TLS listener bound");
        tokio::spawn(edge::run(edge, tls, listener));
        Ok(vec![
            kn_core::service(
                bootstrap,
                kn_core::tenancy::CoreSegments::new(Some(identity.issuer.path())),
                Arc::clone(&field_keys),
                // No kn-notify and no tenant-chosen destination in the conformance run.
                kn_core::config::Outbound::webpki(),
                BUILD.name,
                MIGRATE_COMMAND,
            )?,
            kn_identity::service(bootstrap, &identity, Topology::AllInOne, BUILD.name, MIGRATE_COMMAND)?,
        ])
    })
}

/// `env` plus the [`GENERATED`] values; the names of those `env` already sets, if any.
pub fn serve_vars(env: Vec<(String, String)>, signer: &TestSigner) -> Result<Vec<(String, String)>, Vec<String>> {
    let set: Vec<String> = env
        .iter()
        .filter(|(name, _)| GENERATED.contains(&name.as_str()))
        .map(|(name, _)| name.clone())
        .collect();
    if !set.is_empty() {
        return Err(set);
    }
    let members = kn_identity::keys::testing::generate(KeySize::Rsa3072);
    let jwk_set = serde_json::json!({ "keys": [kn_identity::keys::testing::private_jwk(&members, Some(KID))] });
    let mut vars = env;
    vars.extend([
        (ASSERTION_PUBLIC_KEYS.to_owned(), signer.public_key_pem()),
        (INTERNAL_TOKEN.to_owned(), b64url(&random_bytes::<32>())),
        (ENCRYPTION_KEY.to_owned(), STANDARD.encode(random_bytes::<32>())),
        (JWK_SET.to_owned(), jwk_set.to_string()),
    ]);
    Ok(vars)
}

/// Both configs, as `kn serve` reads them: `kn_config`'s, which accepts kn-identity's declared
/// variables, then kn-identity's with core on the loopback `SERVER_PORT`.
pub fn config_from(vars: Vec<(String, String)>) -> Result<(Bootstrap, IdentityConfig), Vec<ConfigErrors>> {
    let vars: BTreeMap<String, String> = vars.into_iter().collect();
    let bootstrap = Bootstrap::from_vars_with(vars.clone(), &[kn_identity::config::VARS]);
    let port = bootstrap.as_ref().map_or(8080, |b| b.server_port);
    let loopback = Url::parse(&format!("http://127.0.0.1:{port}")).ok();
    let identity = IdentityConfig::from_vars(&vars, Topology::AllInOne, port, loopback.clone(), loopback);
    match (bootstrap, identity) {
        (Ok(b), Ok(i)) => Ok((b, i)),
        (b, i) => Err([b.err(), i.err()].into_iter().flatten().collect()),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn env() -> Vec<(String, String)> {
        [
            ("DATABASE_URL", "postgres://kn_app@postgres:5432/kelta_next"),
            ("NATS_URL", "nats://nats:4222"),
            ("KELTA_AUTH_ISSUER_URI", "https://op.example.test:8443"),
            ("KN_IDENTITY_HASH_KEY", "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8"),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .collect()
    }

    #[test]
    fn serve_makes_its_own_keys_and_the_configs_accept_them() {
        let signer = TestSigner::new();
        let vars = serve_vars(env(), &signer).unwrap();
        let (bootstrap, identity) = config_from(vars.clone()).unwrap();
        assert_eq!(bootstrap.assertion_public_keys, vec![signer.public_key_pem()]);
        assert_eq!(identity.core_url.as_str(), "http://127.0.0.1:8080/");
        assert_eq!(
            identity.issuer.tenant_issuer("acme"),
            "https://op.example.test:8443/acme"
        );
        assert!(identity.issuer.is_secure(), "https: __Host- cookies, as in production");
        // A fresh key set and token each time.
        let again = serve_vars(env(), &TestSigner::new()).unwrap();
        for name in [INTERNAL_TOKEN, ENCRYPTION_KEY, JWK_SET] {
            let value = |vars: &[(String, String)]| vars.iter().find(|(k, _)| k == name).unwrap().1.clone();
            assert_ne!(value(&vars), value(&again), "{name}");
        }
    }

    #[test]
    fn a_generated_variable_in_the_environment_is_refused() {
        let mut vars = env();
        vars.push((INTERNAL_TOKEN.to_owned(), "x".repeat(40)));
        vars.push((JWK_SET.to_owned(), "{}".to_owned()));
        let set = serve_vars(vars, &TestSigner::new()).unwrap_err();
        assert_eq!(set, [INTERNAL_TOKEN, JWK_SET]);
    }

    #[test]
    fn config_problems_never_print_a_value() {
        let mut vars = serve_vars(env(), &TestSigner::new()).unwrap();
        vars.retain(|(k, _)| k != "KELTA_AUTH_ISSUER_URI");
        vars.push(("KELTA_AUTH_ISSUER_URI".to_owned(), "http://op.example.test".to_owned()));
        let problems = config_from(vars.clone()).unwrap_err();
        let text: String = problems.iter().map(ToString::to_string).collect();
        assert!(text.contains("KELTA_AUTH_ISSUER_URI"), "{text}");
        for (_, value) in &vars {
            assert!(
                value.len() < 12 || !text.contains(value.as_str()),
                "a value was printed: {text}"
            );
        }
    }
}
