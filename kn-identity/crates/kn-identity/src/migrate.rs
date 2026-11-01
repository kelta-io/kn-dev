//! kn-identity's schema writer (spec p1/02): the `identity` schema's migrations (history table
//! `_kn_migrations_identity`) and one step that provisions its KV buckets (spec 05 C15: a
//! module's streams are provisioned by its own migrate job). `kn migrate` runs both after
//! core's; `kn-identity migrate` runs them alone in a split install, after `kn-core migrate`.
//! `serve` never migrates: it checks the schema and the buckets and logs this command when
//! either is behind.

use std::process::ExitCode;
use std::time::Duration;

use kn_config::{DatabaseBootstrap, EXIT_CONFIG, NatsBootstrap};
use kn_db::migrate::{Failures, Migrations, Step};
use kn_nats::{Nats, NatsOptions};

use crate::store::kv::{self, Bucket};

/// The repo name of the migration set.
pub const REPO: &str = "identity";

/// The command a schema that is behind names in the split topology.
pub const MIGRATE_COMMAND: &str = "kn-identity migrate";

/// The step that creates or updates the KV buckets.
pub const PROVISION_BUCKETS: &str = "provision-identity-buckets";

const NATS_CONNECT_TIMEOUT: Duration = Duration::from_secs(30);
const NATS_DRAIN_TIMEOUT: Duration = Duration::from_secs(5);

/// The `identity` schema's migrations.
pub fn migrations() -> Migrations {
    Migrations::new(REPO, sqlx::migrate!("./migrations"))
}

/// The steps after the migrations, run by `binary`.
pub fn steps(nats: kn_config::Nats, binary: &'static str) -> Vec<Step> {
    vec![provision_buckets(nats, binary)]
}

/// Creates or updates the four buckets. Each bucket's `max_bytes` is its seeded default
/// (`identity.stream.<slug>.max-bytes`): kn-identity reads no core table, and migrate runs before
/// core serves the settings API (deviation recorded in spec p1/09a §5).
pub fn provision_buckets(nats: kn_config::Nats, binary: &'static str) -> Step {
    Step::new(PROVISION_BUCKETS, move |_db| {
        let nats = nats.clone();
        Box::pin(async move { provision(&nats, binary).await.map_err(|e| failure(&e)) })
    })
}

/// Connects, provisions the buckets, drains.
pub async fn provision(nats: &kn_config::Nats, binary: &'static str) -> Result<(), String> {
    let connection = Nats::connect(nats, binary, NatsOptions::default()).map_err(|e| e.to_string())?;
    connection
        .wait_connected(NATS_CONNECT_TIMEOUT)
        .await
        .map_err(|e| e.to_string())?;
    let mut result = kv::provision(connection.jetstream(), Bucket::default_max_bytes).await;
    // KN_REVOCATIONS, kn-nats's declaration (spec p1/09b X4): kn-identity's relay writes it and
    // serve is not ready without it. Provisioning is idempotent and the values are fixed in
    // code, so core's migrate and this one may both run it.
    if result.is_ok() {
        result = kn_nats::buckets::provision(&connection, &[kn_nats::buckets::KN_REVOCATIONS])
            .await
            .map(|_| ())
            .map_err(|e| e.to_string());
    }
    if let Err(error) = connection.drain(NATS_DRAIN_TIMEOUT).await {
        tracing::warn!(%error, "NATS drain failed");
    }
    result?;
    for bucket in Bucket::ALL {
        tracing::info!(bucket = bucket.name(), "bucket provisioned");
    }
    Ok(())
}

fn failure(error: &str) -> Failures {
    let mut failures = Failures::new();
    failures.push(error.to_owned());
    failures
}

/// `kn-identity migrate`: reads only the `DATABASE_*` and `NATS_*` values.
pub fn main() -> ExitCode {
    let nats = match NatsBootstrap::from_env() {
        Ok(bootstrap) => bootstrap.nats,
        Err(nats_errors) => {
            if let Err(database_errors) = DatabaseBootstrap::from_env() {
                for line in database_errors.to_string().lines() {
                    eprintln!("config error: {line}");
                }
            }
            for line in nats_errors.to_string().lines() {
                eprintln!("config error: {line}");
            }
            return ExitCode::from(EXIT_CONFIG);
        }
    };
    kn_db::migrate::main(
        crate::BUILD.name,
        crate::BUILD.version,
        vec![migrations()],
        steps(nats, crate::BUILD.name),
    )
}
